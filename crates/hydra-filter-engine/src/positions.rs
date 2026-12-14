//! Position-sequence compiler for the ingress fast path.
//!
//! Return one 256-bit byte set per position. A table match must prove the
//! entire predicate. `None` always means to use ordinary packet evaluation.
use crate::expression::CompiledExpression;
use crate::{
    Action, Comparison, CompiledSnapshot, FieldValue, FilterType, InspectionDirection,
    InspectionScope, Mode,
};
use regex_syntax::hir::{Class, HirKind};

/// Hard bound on the returned sequence. Longer exact matches are real but
/// unrepresentable here; they fall back to ordinary userspace evaluation.
pub(crate) const MAX_INGRESS_POSITIONS: usize = 32;

/// Bounds the compiler itself, independent of the (already bounded) pattern
/// length: nesting depth and visited HIR nodes during expansion.
const MAX_COMPILE_DEPTH: usize = 32;
const MAX_COMPILE_NODES: usize = 512;

impl CompiledSnapshot {
    /// Only a leading, unconditional ingress packet drop can bypass userspace.
    /// Bit `b % 64` of word `b / 64` accepts byte `b` at that position.
    pub fn ingress_drop_pattern(&self, service_id: &str) -> Option<Vec<[u64; 4]>> {
        // Keep priority and ID order. A window-only checker cannot govern a packet.
        let compiled = self.rules.iter().find(|c| {
            c.rule.enabled
                && c.services.contains_key(service_id)
                && (c.rule.filter_type == FilterType::Regex
                    || c.rule
                        .inspection
                        .as_ref()
                        .is_none_or(|s| s.scope != InspectionScope::StreamWindow))
        })?;
        let rule = &compiled.rule;
        let spec = rule.inspection.as_ref()?;
        if rule.filter_type != FilterType::Regex
            || rule.mode != Mode::Enforce
            || rule.action != Action::DropPacket
            || rule.expires_at_ms.is_some()
            || spec.scope != InspectionScope::PacketPayload
            || spec.direction == InspectionDirection::ServerToClient
        {
            return None;
        }
        let mut expr = &compiled.expression;
        loop {
            match expr {
                CompiledExpression::Scoped {
                    direction: hydra_domain::RuleDirection::ClientToServer,
                    child,
                } => expr = child,
                CompiledExpression::All(children) | CompiledExpression::Any(children)
                    if children.len() == 1 =>
                {
                    expr = &children[0]
                }
                CompiledExpression::Predicate {
                    field,
                    op: Comparison::Contains,
                    value: FieldValue::Bytes(bytes),
                    ..
                } if field == "raw.bytes" => {
                    return positions_from_literal(bytes);
                }
                CompiledExpression::Predicate {
                    field,
                    op: Comparison::Regex,
                    regex,
                    ..
                } if field == "raw.bytes" => {
                    // Use the *same* compiled pattern the evaluator runs:
                    // `as_str` carries the hydra_bytes_v1 lowering (raw-byte
                    // escapes wrapped in `(?-u:...)`), so HIR compilation
                    // cannot diverge from what actually matched.
                    let regex = regex.as_ref()?;
                    return positions_from_pattern(regex.as_str());
                }
                _ => return None,
            }
        }
    }
}

/// A plain byte literal becomes one singleton byte set per byte.
fn positions_from_literal(bytes: &[u8]) -> Option<Vec<[u64; 4]>> {
    if bytes.is_empty() || bytes.len() > MAX_INGRESS_POSITIONS {
        return None;
    }
    Some(bytes.iter().map(|b| singleton(*b)).collect())
}

/// Compile an exact-length pattern string into per-position byte sets using
/// the `regex-syntax` HIR with `utf8(false)` (byte-oriented, matching the
/// `regex::bytes` evaluation the engine performs).
fn positions_from_pattern(pattern: &str) -> Option<Vec<[u64; 4]>> {
    // The source length was checked before adding the binary-mode wrapper.
    let hir = regex_syntax::ParserBuilder::new()
        .utf8(false)
        .build()
        .parse(pattern)
        .ok()?;
    let mut nodes = 0usize;
    let sets = hir_positions(&hir, 0, &mut nodes)?;
    if sets.is_empty() || sets.len() > MAX_INGRESS_POSITIONS {
        return None;
    }
    Some(sets)
}

fn hir_positions(
    hir: &regex_syntax::hir::Hir,
    depth: usize,
    nodes: &mut usize,
) -> Option<Vec<[u64; 4]>> {
    *nodes += 1;
    if depth > MAX_COMPILE_DEPTH || *nodes > MAX_COMPILE_NODES {
        return None;
    }
    match hir.kind() {
        HirKind::Empty => None,
        HirKind::Literal(literal) => positions_from_literal(&literal.0),
        HirKind::Class(class) => {
            let set = match class {
                Class::Bytes(bytes) => {
                    class_set(bytes.ranges().iter().map(|r| r.start()..=r.end()))
                }
                // A Unicode class is decodable only when it cannot name a
                // non-ASCII codepoint; anything else is unrepresentable here
                // (the engine's regex is Unicode-aware, so e.g. `.` and `\w`
                // match whole UTF-8 sequences, not single bytes).
                Class::Unicode(unicode)
                    if unicode
                        .ranges()
                        .last()
                        .is_some_and(|r| (r.end() as u32) < 0x80) =>
                {
                    class_set(
                        unicode
                            .ranges()
                            .iter()
                            .map(|r| (r.start() as u32) as u8..=(r.end() as u32) as u8),
                    )
                }
                Class::Unicode(_) => return None,
            };
            Some(vec![set])
        }
        HirKind::Look(_) => None,
        HirKind::Capture(capture) => hir_positions(&capture.sub, depth + 1, nodes),
        HirKind::Concat(parts) => {
            let mut sets = Vec::new();
            for part in parts {
                sets.extend(hir_positions(part, depth + 1, nodes)?);
                if sets.len() > MAX_INGRESS_POSITIONS {
                    return None;
                }
            }
            Some(sets)
        }
        HirKind::Alternation(_) => None,
        HirKind::Repetition(repetition) => {
            // Only exact repetitions (`{n}` with n >= 1) have a fixed length.
            // A zero count collapses to empty — conservative fallback — and
            // it also bounds nested empty repeats (`(A{0}){5}` never expands
            // anything and never loops).
            let count = repetition.max?;
            if count != repetition.min || count == 0 {
                return None;
            }
            let count = count as usize;
            let sub = hir_positions(&repetition.sub, depth + 1, nodes)?;
            let unit = sub.len();
            if unit == 0 || count > MAX_INGRESS_POSITIONS / unit {
                return None;
            }
            let mut sets = Vec::with_capacity(count * unit);
            for _ in 0..count {
                sets.extend_from_slice(&sub);
            }
            Some(sets)
        }
    }
}

fn class_set(ranges: impl Iterator<Item = std::ops::RangeInclusive<u8>>) -> [u64; 4] {
    let mut set = [0u64; 4];
    for range in ranges {
        for byte in range {
            set[byte as usize / 64] |= 1u64 << (byte % 64);
        }
    }
    set
}

fn singleton(byte: u8) -> [u64; 4] {
    let mut set = [0u64; 4];
    set[byte as usize / 64] = 1u64 << (byte % 64);
    set
}
