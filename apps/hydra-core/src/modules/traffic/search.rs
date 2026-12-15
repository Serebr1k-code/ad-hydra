//! Resumable, bounded, literal search over decoded Core-retained traffic.
//!
//! No FTS table, no projection column and no migration: every request scans the
//! zstd backing rows in small chunks through `Database::run`, so the shared
//! SQLite mutex is never held for the whole budget. Rows that fail zstd/UTF-8
//! decoding are skipped and counted, never fatal.
use super::repository::Traffic;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Instant;

/// Rows visited per request (hard cap).
const MAX_SCANNED: u64 = 5_000;
/// Wall-clock budget per request.
const MAX_MS: u128 = 750;
/// Decoded-text budget per request.
const MAX_DECODED_BYTES: usize = 32 * 1024 * 1024;
/// Small chunk so one `Database::run` call yields quickly.
const CHUNK_ROWS: usize = 100;
/// Per-row decoded bound; matches the widened (DECISIONS066, 512 KiB) row cap.
const MAX_ROW_BYTES: usize = super::ingest::projection::MAX_ROW_BYTES;
/// Per-row retained-byte bound for hex decoding (a 2/1-encoded 512 KiB row).
const MAX_ROW_RAW_BYTES: usize = super::ingest::projection::MAX_ROW_BYTES;
/// Compiled-regex resource caps (pattern bytes are separately capped).
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;
const REGEX_DFA_SIZE_LIMIT: usize = 1024 * 1024;
/// Hex snippet window in bytes around the match.
const HEX_SNIPPET_BYTES: usize = 24;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 50;

/// Matching mode. Absent (`Text`) is the historical literal, case-insensitive
/// behavior; existing callers and tests are unchanged by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    #[default]
    Text,
    Regex,
    Hex,
}

impl SearchMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "text" => Some(Self::Text),
            "regex" => Some(Self::Regex),
            "hex" => Some(Self::Hex),
            _ => None,
        }
    }
}

/// Prepared matcher for one request: compiled once, before the scan permit is
/// taken, so a bad pattern is rejected without occupying a search slot.
#[derive(Clone, Debug)]
pub enum Matcher {
    /// Literal, case-insensitive text (the historical behavior).
    Text(regex::Regex),
    /// User regex, case-sensitive; bounded compile with no backtracking engine.
    Regex(regex::Regex),
    /// Strict hex pairs, matched against retained original bytes only.
    Hex(Vec<u8>),
}

impl Matcher {}

/// Compile the matcher for one query, applying every mode-specific validation
/// bound. An invalid or over-budget pattern is a rejection with a clear error,
/// never silently treated as text.
pub fn prepare(q: &SearchQuery) -> anyhow::Result<Matcher> {
    match q.mode {
        SearchMode::Text => {
            validate_text(&q.q)?;
            Ok(Matcher::Text(literal_regex(&q.q)?))
        }
        SearchMode::Regex => {
            anyhow::ensure!(
                (1..=256).contains(&q.q.len()) && !q.q.chars().any(char::is_control),
                "invalid regex pattern: must be 1..=256 bytes without control characters"
            );
            let regex = regex::RegexBuilder::new(&q.q)
                .case_insensitive(false)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
                .build()
                .map_err(|error| anyhow::anyhow!("invalid regex pattern: {error}"))?;
            Ok(Matcher::Regex(regex))
        }
        SearchMode::Hex => {
            let bytes = parse_hex(&q.q)?;
            anyhow::ensure!(
                (1..=MAX_LIMIT * 8).contains(&bytes.len()),
                "invalid hex pattern: must decode to at least one byte"
            );
            Ok(Matcher::Hex(bytes))
        }
    }
}

fn validate_text(q: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        (2..=256).contains(&q.len()) && !q.chars().any(char::is_control),
        "search text must be 2..=256 bytes without control characters"
    );
    Ok(())
}

fn literal_regex(pattern: &str) -> anyhow::Result<regex::Regex> {
    regex::RegexBuilder::new(&regex::escape(pattern))
        .case_insensitive(true)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
        .build()
        .map_err(|error| anyhow::anyhow!("invalid search text: {error}"))
}

/// Strict hex pairs with optional single spaces between bytes (`00 ff 1a`).
/// Odd digits, other characters and doubled spaces are rejections.
pub fn parse_hex(raw: &str) -> anyhow::Result<Vec<u8>> {
    let mut digits = 0u8;
    let mut previous_space = false;
    let mut first = true;
    let mut out = Vec::new();
    let mut current = 0u8;
    for ch in raw.chars() {
        if ch == ' ' {
            anyhow::ensure!(
                digits == 0 && !first && !previous_space,
                "invalid hex pattern: a space may only separate whole bytes"
            );
            previous_space = true;
            continue;
        }
        previous_space = false;
        let value = ch.to_digit(16).filter(|_| ch.is_ascii_hexdigit());
        anyhow::ensure!(
            digits < 2 && ch.is_ascii(),
            "invalid hex pattern: expected strict hex digit pairs"
        );
        current = (current << 4)
            | value.ok_or_else(|| {
                anyhow::anyhow!("invalid hex pattern: expected strict hex digit pairs")
            })? as u8;
        digits += 1;
        if digits == 2 {
            out.push(current);
            current = 0;
            digits = 0;
            first = false;
        }
    }
    anyhow::ensure!(
        digits == 0 && !previous_space,
        "invalid hex pattern: trailing half byte or space"
    );
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchScope {
    Messages,
    Flows,
    Both,
}

impl SearchScope {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "messages" => Some(Self::Messages),
            "flows" => Some(Self::Flows),
            "both" => Some(Self::Both),
            _ => None,
        }
    }
    fn messages(self) -> bool {
        matches!(self, Self::Messages | Self::Both)
    }
    fn flows(self) -> bool {
        matches!(self, Self::Flows | Self::Both)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    Message,
    Flow,
}

impl SearchKind {
    fn literal(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Flow => "flow",
        }
    }
    fn prefix(self) -> char {
        match self {
            Self::Message => 'm',
            Self::Flow => 'f',
        }
    }
}

/// Opaque continuation: the last **scanned** row, hit or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchCursor {
    pub kind: SearchKind,
    pub seq: i64,
    pub occurred_ms: i64,
}

impl SearchCursor {
    pub fn format(self) -> String {
        format!("{}:{}:{}", self.kind.prefix(), self.seq, self.occurred_ms)
    }
    pub fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.split(':');
        let kind = match parts.next()? {
            "m" => SearchKind::Message,
            "f" => SearchKind::Flow,
            _ => return None,
        };
        let seq = parts.next()?.parse().ok().filter(|seq| *seq >= 0)?;
        let occurred_ms = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            kind,
            seq,
            occurred_ms,
        })
    }
}

#[derive(Clone, Debug)]
pub struct SearchQuery {
    pub q: String,
    pub mode: SearchMode,
    pub scope: SearchScope,
    pub service_id: Option<String>,
    /// Optional flow scope: when set, every scanned branch is restricted to
    /// rows of this flow in SQL, before the chunk `LIMIT`.
    pub flow_id: Option<String>,
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    pub has_flag: Option<bool>,
    pub after: Option<SearchCursor>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SearchCoverage {
    pub scanned: u64,
    pub truncated: bool,
    pub continuation: bool,
    pub undecodable: u64,
    /// False: the haystack is no longer decoded-only — capture rows are also
    /// searched over the stored lossy text of their retained original bytes.
    pub decoded_only: bool,
    /// True: the retained raw capture (the stored bytes of the scanned rows)
    /// is searched — byte-exact in Hex mode, as lossy stored text in
    /// Text/Regex. What is still never searched: Guard raw spool bytes
    /// outside the retained window.
    pub raw_history_searched: bool,
    /// Rows scanned whose retained original bytes were unavailable for byte
    /// search (older rows, or rows whose preview was dropped by the row cap).
    /// Greater than zero means "no match" is not a definitive negative.
    #[serde(default)]
    pub byte_unavailable: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchPage {
    pub items: Vec<Value>,
    pub next_cursor: Option<String>,
    pub coverage: SearchCoverage,
    pub took_ms: u64,
}

struct Candidate {
    kind: SearchKind,
    seq: i64,
    occurred_ms: i64,
    id: String,
    flow_id: String,
    service_id: String,
    data: Vec<u8>,
    flagged: bool,
}

impl Traffic {
    /// Bounded search over all retained decoded rows. One call is one unit;
    /// `next_cursor` continues strictly after the last scanned row.
    pub async fn search(&self, q: SearchQuery) -> anyhow::Result<SearchPage> {
        let matcher = prepare(&q)?;
        self.search_with(q, matcher).await
    }

    /// Search with a matcher already compiled and validated before the scan
    /// permit was taken (the WebSocket path rejects bad patterns pre-job).
    pub async fn search_with(
        &self,
        q: SearchQuery,
        matcher: Matcher,
    ) -> anyhow::Result<SearchPage> {
        validate(&q)?;
        let limit = q.limit.unwrap_or(DEFAULT_LIMIT);
        // At most two global searches; saturation is retryable, never queued.
        let _permit = self
            .searches
            .clone()
            .try_acquire_owned()
            .map_err(|_| anyhow::anyhow!("search_busy"))?;
        let started = Instant::now();
        // Live-refreshed compiled highlight pattern (settings save hook).
        let pattern = self.highlight();
        // Task 14: lazily mark older traffic when it is searched, so existing
        // flows get the badge and retention protection when seen.
        let mark_pattern = std::sync::Arc::new(pattern.clone());
        let mut scanned = 0u64;
        let mut undecodable = 0u64;
        let mut byte_unavailable = 0u64;
        let mut decoded_bytes = 0usize;
        let mut items = Vec::new();
        let mut cursor = q.after;
        let mut truncated = false;
        let mut exhausted = false;
        'chunks: while items.len() < limit {
            if scanned >= MAX_SCANNED
                || decoded_bytes >= MAX_DECODED_BYTES
                || started.elapsed().as_millis() >= MAX_MS
            {
                truncated = true;
                break;
            }
            let after = cursor;
            let scope = q.scope;
            let service = q.service_id.clone();
            let since = q.since_ms;
            let until = q.until_ms;
            let has_flag = q.has_flag;
            let flow_id = q.flow_id.clone();
            let (sql, values) = chunk_sql(scope, after, service, flow_id, since, until, has_flag);
            // One Arc clone per chunk: the marking pattern stays alive for the
            // loop without being moved away by the `move` closure.
            let mark_pattern = mark_pattern.clone();
            let rows = self
                .auth
                .db
                .run(move |db| {
                    let mut statement = db.prepare(&sql)?;
                    let rows = statement
                        .query_map(rusqlite::params_from_iter(values), |row| {
                            Ok(Candidate {
                                kind: match row.get::<_, String>(0)?.as_str() {
                                    "message" => SearchKind::Message,
                                    _ => SearchKind::Flow,
                                },
                                seq: row.get(1)?,
                                occurred_ms: row.get(2)?,
                                id: row.get(3)?,
                                flow_id: row.get(4)?,
                                service_id: row.get(5)?,
                                data: row.get(6)?,
                                flagged: row.get(7)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    // Task 14: lazy marking while searched. Only a positive
                    // match writes a mark; the per-row input is bounded by the
                    // row cap. Already-marked flows are skipped cheaply.
                    if let Some(pattern) = mark_pattern.as_ref() {
                        for row in &rows {
                            if row.kind != SearchKind::Message {
                                continue;
                            }
                            if let Some(text) = hydra_compression::decode(&row.data, MAX_ROW_BYTES)
                                .ok()
                                .and_then(|bytes| String::from_utf8(bytes).ok())
                                && let Ok(data) = serde_json::from_str::<Value>(&text)
                            {
                                let _ = super::repository::mark_flow_if_pattern_matches(
                                    db,
                                    Some(pattern),
                                    &row.flow_id,
                                    &row.service_id,
                                    &data,
                                );
                            }
                        }
                    }
                    Ok(rows)
                })
                .await?;
            let chunk_len = rows.len();
            let short = chunk_len < CHUNK_ROWS;
            let mut processed = 0usize;
            for row in rows {
                // The cursor advances for every row actually visited, hit or not,
                // so a budget break never re-scans or skips a row.
                scanned += 1;
                processed += 1;
                cursor = Some(SearchCursor {
                    kind: row.kind,
                    seq: row.seq,
                    occurred_ms: row.occurred_ms,
                });
                let decoded = match hydra_compression::decode(&row.data, MAX_ROW_BYTES)
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                {
                    Some(text) => text,
                    None => {
                        undecodable += 1;
                        continue;
                    }
                };
                decoded_bytes = decoded_bytes.saturating_add(decoded.len());
                let Ok(data) = serde_json::from_str::<Value>(&decoded) else {
                    undecodable += 1;
                    continue;
                };
                // Hex mode matches the retained ORIGINAL bytes of the row only:
                // never the lossy text projection, and never across rows, TCP
                // gaps, directions or UDP datagram boundaries (one row is one
                // observed packet/datagram).
                let snippet = match &matcher {
                    Matcher::Hex(needle) => {
                        // Flow rows carry metadata only, never payload bytes:
                        // they are skipped without an unavailable count.
                        if row.kind == SearchKind::Flow {
                            continue;
                        }
                        let Some(raw) = retained_bytes(&data) else {
                            byte_unavailable += 1;
                            continue;
                        };
                        hex_snippet(&raw, needle)
                    }
                    Matcher::Text(regex) | Matcher::Regex(regex) => {
                        // Full decoded row text (values and field names), plus
                        // — for capture rows — the stored lossy text of the
                        // retained original bytes. Text/Regex therefore scan
                        // the SAME stored content Hex scans: a text needle
                        // finds what the same bytes find in Hex mode.
                        let mut text = super::text::search_text(row.kind.literal(), &data);
                        if row.kind == SearchKind::Message {
                            append_stored_text(&mut text, &data);
                        }
                        super::text::snippet(&text, regex)
                    }
                };
                let Some(snippet) = snippet else {
                    if decoded_bytes >= MAX_DECODED_BYTES || started.elapsed().as_millis() >= MAX_MS
                    {
                        break;
                    }
                    continue;
                };
                let flag_spans = super::text::flag_spans(&snippet.text, pattern.as_ref());
                let message_id = match row.kind {
                    SearchKind::Message => json!(row.id),
                    SearchKind::Flow => Value::Null,
                };
                items.push(json!({
                    "kind": row.kind.literal(),
                    "flow_id": row.flow_id,
                    "message_id": message_id,
                    // The message's actual backing row sequence, so the
                    // explorer can page the flow's messages from a hit.
                    "stream_sequence": if row.kind == SearchKind::Message {
                        json!(row.seq)
                    } else {
                        Value::Null
                    },
                    "service_id": row.service_id,
                    "occurred_ms": row.occurred_ms,
                    "direction": data.get("direction").and_then(Value::as_i64),
                    "protocol_id": data.get("protocol_id").cloned().unwrap_or(Value::Null),
                    "snippet": snippet.text,
                    "snippet_truncated": snippet.truncated,
                    "spans": snippet.spans,
                    "flag_spans": flag_spans,
                    "has_flag": row.flagged,
                }));
                if items.len() >= limit
                    || scanned >= MAX_SCANNED
                    || decoded_bytes >= MAX_DECODED_BYTES
                    || started.elapsed().as_millis() >= MAX_MS
                {
                    break;
                }
            }
            if items.len() >= limit {
                break;
            }
            if processed < chunk_len {
                // A row/time/byte budget stopped this chunk early: rows remain.
                truncated = true;
                break;
            }
            if short {
                // Every retained row was scanned and the page is not full.
                exhausted = true;
                break 'chunks;
            }
            // Yield so auth/ingest/SSE work between bounded chunks.
            tokio::task::yield_now().await;
        }
        let continuation = !exhausted;
        let next_cursor = if exhausted {
            None
        } else {
            cursor.map(SearchCursor::format)
        };
        Ok(SearchPage {
            items,
            next_cursor,
            coverage: SearchCoverage {
                scanned,
                truncated,
                continuation,
                undecodable,
                decoded_only: false,
                raw_history_searched: true,
                byte_unavailable,
            },
            took_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        })
    }
}

fn validate(q: &SearchQuery) -> anyhow::Result<()> {
    validate_text(&q.q)?;
    anyhow::ensure!(
        q.service_id
            .as_ref()
            .is_none_or(|s| !s.is_empty() && s.len() <= 128),
        "invalid search service"
    );
    anyhow::ensure!(
        q.flow_id
            .as_ref()
            .is_none_or(|f| !f.is_empty() && f.len() <= 128),
        "invalid search flow"
    );
    anyhow::ensure!(
        q.since_ms.zip(q.until_ms).is_none_or(|(a, b)| a <= b),
        "invalid search time range"
    );
    anyhow::ensure!(
        (1..=MAX_LIMIT).contains(&q.limit.unwrap_or(DEFAULT_LIMIT)),
        "invalid search limit"
    );
    // A continuation cursor is only valid for the scope that produced it;
    // changing scope mid-scan would silently skip or duplicate rows.
    anyhow::ensure!(
        q.after.is_none_or(|after| match q.scope {
            SearchScope::Both => true,
            SearchScope::Messages => after.kind == SearchKind::Message,
            SearchScope::Flows => after.kind == SearchKind::Flow,
        }),
        "invalid search cursor for scope"
    );
    Ok(())
}

/// Bounded hex encoding of retained original bytes (lowercase pairs).
fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0xf) as usize] as char);
    }
    out
}

/// The retained original bytes of one projected row, when fully available.
///
/// Rows that never carried raw bytes (older rows) and rows whose preview was
/// dropped or truncated by the row cap return `None`: matching a partial
/// prefix would let a definitive "no match" rest on unseen bytes.
pub(super) fn retained_bytes(data: &Value) -> Option<Vec<u8>> {
    if data.get("preview_truncated").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let hex = data.get("preview_hex").and_then(Value::as_str)?;
    if hex.len() > 2 * MAX_ROW_RAW_BYTES {
        return None;
    }
    parse_hex(hex).ok()
}

/// Append the stored text of one capture row's retained bytes to the search
/// haystack: the lossy UTF-8 of the retained original bytes (`preview_hex`)
/// when present — exactly what Hex byte-searches — or the stored lossy
/// preview strings (`preview`, `display_text`) for rows that never carried
/// hex bytes. Decoded fields, already in `text`, always stay preferred: they
/// are searched first and the appended raw text never removes a match.
fn append_stored_text(text: &mut String, data: &Value) {
    let retained = retained_bytes(data)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .or_else(|| {
            data.get("preview")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            data.get("display_text")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    if let Some(stored) = retained {
        push_search_line(text, &stored);
    }
}

/// One newline-separated search line without empty segments.
fn push_search_line(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(text);
}

/// Bounded hex-dump snippet around the first byte match, with UTF-16 spans.
fn hex_snippet(bytes: &[u8], needle: &[u8]) -> Option<super::text::Snippet> {
    if needle.is_empty() || bytes.len() < needle.len() {
        return None;
    }
    let start = bytes
        .windows(needle.len())
        .position(|window| window == needle)?;
    let end = start + needle.len();
    let window_start = start.saturating_sub(HEX_SNIPPET_BYTES);
    let window_end = (end + HEX_SNIPPET_BYTES).min(bytes.len());
    let mut text = String::new();
    if window_start > 0 {
        text.push('…');
    }
    for (index, byte) in bytes[window_start..window_end].iter().enumerate() {
        if index > 0 {
            text.push(' ');
        }
        text.push_str(&encode_hex(std::slice::from_ref(byte)));
    }
    if window_end < bytes.len() {
        text.push('…');
    }
    let prefix = usize::from(window_start > 0);
    let match_start = prefix + 3 * (start - window_start);
    let match_end = match_start + (3 * (end - window_start) - 1);
    Some(super::text::Snippet {
        truncated: window_start > 0 || window_end < bytes.len(),
        text,
        spans: vec![[match_start, match_end]],
    })
}

pub(super) fn chunk_sql(
    scope: SearchScope,
    cursor: Option<SearchCursor>,
    service: Option<String>,
    flow: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
    has_flag: Option<bool>,
) -> (String, Vec<rusqlite::types::Value>) {
    let mut parts = Vec::new();
    let mut values = Vec::new();
    if scope.messages() {
        let (sql, mut branch_values) = branch(
            SearchKind::Message,
            "traffic_messages_zstd",
            "id",
            "t.flow_id",
            cursor,
            service.as_deref(),
            flow.as_deref(),
            since,
            until,
            has_flag,
        );
        parts.push(sql);
        values.append(&mut branch_values);
    }
    if scope.flows() {
        let (sql, mut branch_values) = branch(
            SearchKind::Flow,
            "traffic_flows_zstd",
            "id",
            "t.id",
            cursor,
            service.as_deref(),
            flow.as_deref(),
            since,
            until,
            has_flag,
        );
        parts.push(sql);
        values.append(&mut branch_values);
    }
    // Ordering by the constant `kind` inside a branch stops SQLite using
    // (occurred_ms, seq) and sorts the entire archive, including payloads.
    // No row outside a branch's first chunk can enter the merged first chunk.
    let order = format!("ORDER BY t.occurred_ms DESC,t.seq DESC LIMIT {CHUNK_ROWS}");
    let sql = if scope == SearchScope::Both {
        format!(
            "SELECT * FROM ({} {order}) UNION ALL SELECT * FROM ({} {order})
             ORDER BY occurred_ms DESC,kind ASC,seq DESC LIMIT {CHUNK_ROWS}",
            parts[0], parts[1]
        )
    } else {
        format!("{} {order}", parts[0])
    };
    (sql, values)
}

#[allow(clippy::too_many_arguments)]
fn branch(
    kind: SearchKind,
    table: &str,
    id_column: &str,
    flow_ref: &str,
    cursor: Option<SearchCursor>,
    service: Option<&str>,
    flow: Option<&str>,
    since: Option<i64>,
    until: Option<i64>,
    has_flag: Option<bool>,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value as Sql;
    let flagged = format!(
        "(EXISTS(SELECT 1 FROM flag_events fe WHERE fe.flow_id={flow_ref}) OR EXISTS(SELECT 1 FROM traffic_favorites fv WHERE fv.flow_id={flow_ref} AND fv.has_flag=1) OR EXISTS(SELECT 1 FROM traffic_flag_marks k WHERE k.flow_id={flow_ref}))"
    );
    let flow_column = if kind == SearchKind::Flow {
        "t.id"
    } else {
        "t.flow_id"
    };
    let mut sql = format!(
        "SELECT '{}' AS kind,t.seq,t.occurred_ms,t.{id_column},{flow_column} AS flow_id,t.service_id,t.data,{flagged} AS flagged FROM {table} t WHERE 1=1",
        kind.literal()
    );
    let mut values = Vec::new();
    if let Some(cursor) = cursor {
        match kind {
            // Same kind: resume strictly after the scanned row.
            _ if cursor.kind == kind => {
                sql.push_str(" AND (t.occurred_ms,t.seq)<(?,?)");
                values.push(Sql::Integer(cursor.occurred_ms));
                values.push(Sql::Integer(cursor.seq));
            }
            // Messages sort after flows within one millisecond.
            SearchKind::Message => {
                sql.push_str(" AND t.occurred_ms<=?");
                values.push(Sql::Integer(cursor.occurred_ms));
            }
            // Flows sort before messages within one millisecond.
            SearchKind::Flow => {
                sql.push_str(" AND t.occurred_ms<?");
                values.push(Sql::Integer(cursor.occurred_ms));
            }
        }
    }
    if let Some(service) = service {
        sql.push_str(" AND t.service_id=?");
        values.push(Sql::Text(service.to_owned()));
    }
    if let Some(flow) = flow {
        // Flow scope is applied in SQL, before the chunk LIMIT, on whichever
        // column identifies the flow in this branch.
        sql.push_str(&format!(" AND {flow_ref}=?"));
        values.push(Sql::Text(flow.to_owned()));
    }
    if let Some(since) = since {
        sql.push_str(" AND t.occurred_ms>=?");
        values.push(Sql::Integer(since));
    }
    if let Some(until) = until {
        sql.push_str(" AND t.occurred_ms<=?");
        values.push(Sql::Integer(until));
    }
    if let Some(has_flag) = has_flag {
        sql.push_str(if has_flag { " AND " } else { " AND NOT " });
        sql.push_str(&flagged);
    }
    (sql, values)
}
