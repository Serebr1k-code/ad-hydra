//! A bounded snapshot for diagnostic checks. Do not hold the SQLite writer
//! while compiling expressions, parsing records or matching captured bytes.
use hydra_domain::{FieldValue, Rule};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) struct Stream {
    pub id: String,
    pub service: String,
    pub state: &'static str,
    pub messages: Vec<String>,
}

pub(crate) fn retained(
    db: &Connection,
    ids: Vec<String>,
    rule: &Rule,
) -> anyhow::Result<Vec<Stream>> {
    let mut flows = db.prepare(
        "SELECT service_id,data,EXISTS(SELECT 1 FROM traffic_favorites
         WHERE flow_id=?1 AND decoded_incomplete=1) FROM traffic_flows WHERE id=?1",
    )?;
    let mut messages = db.prepare(
        "SELECT service_id,data FROM traffic_messages WHERE flow_id=?1 ORDER BY seq LIMIT 257",
    )?;
    let mut bytes_left = 4 * 1024 * 1024usize;
    let mut rows_left = 512usize;
    let mut streams = Vec::with_capacity(ids.len());
    for id in ids {
        let mut stream = Stream {
            id,
            service: String::new(),
            state: "not_retained",
            messages: vec![],
        };
        let flow = flows
            .query_row([&stream.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .optional()?;
        if let Some((service, raw, incomplete)) = flow {
            anyhow::ensure!(
                rule.applies_to(&service),
                "Choose a stream belonging to this filter’s service. (F02)"
            );
            stream.service = service;
            let flow: Value = serde_json::from_str(&raw)?;
            if flow["closed"].is_null() {
                stream.state = "active";
            } else {
                let mut partial = incomplete
                    || flow["decoded_incomplete"] == true
                    || flow["flag_context_evicted"] == true
                    || flow["closed"]["history_truncated"] != false;
                let mut rows = messages.query([&stream.id])?;
                while let Some(row) = rows.next()? {
                    let raw: String = row.get(1)?;
                    if rows_left == 0 || raw.len() > bytes_left || stream.messages.len() == 256 {
                        partial = true;
                        break;
                    }
                    bytes_left -= raw.len();
                    rows_left -= 1;
                    if row.get::<_, String>(0)? != stream.service {
                        partial = true;
                        continue;
                    }
                    stream.messages.push(raw);
                }
                if partial {
                    stream.state = "partial";
                } else if !stream.messages.is_empty() {
                    stream.state = "complete";
                }
            }
        }
        streams.push(stream);
    }
    Ok(streams)
}

pub(crate) fn fields(row: &Value) -> Option<BTreeMap<String, FieldValue>> {
    let side = match row["direction"].as_u64()? {
        1 => "client_to_server",
        2 => "server_to_client",
        _ => return None,
    };
    let mut fields: BTreeMap<String, FieldValue> = match row.get("fields") {
        Some(value) => serde_json::from_value(value.clone()).ok()?,
        None => BTreeMap::new(),
    };
    let payload = super::search::retained_bytes(row)?;
    if payload.len() > hydra_filter_engine::MAX_EVALUATED_FIELD_BYTES {
        return None;
    }
    fields.insert("raw.bytes".into(), FieldValue::Bytes(payload));
    fields.insert(
        "raw.truncated".into(),
        FieldValue::Bool(row["coverage_truncated_bytes"].as_u64().unwrap_or(0) > 0),
    );
    fields.insert("direction".into(), FieldValue::String(side.into()));
    Some(fields)
}
