/**
 * One shared operator vocabulary for raw backend values.
 *
 * Core and Guard identify things with snake_case codes (`apply_status`,
 * `inspection_mode`, `protocol_id`, flag categories, audit actor kinds). This
 * module is the single place that translates those codes into the words an
 * A/D CTF operator uses. Every mapping falls back to the raw value (lightly
 * humanized) so an unknown code from a newer server is still visible instead
 * of being swallowed.
 */

/** `snake_case_code` → `snake case code`; used only as a last-resort fallback. */
export function humanizeCode(value: string): string {
  return value.replace(/[_\.]+/g, ' ').trim()
}

/**
 * The collection-level `apply_status` of the services/filters snapshot:
 * `applied | pending | error` per `apps/hydra-core` (`http.rs`).
 */
export function applyStatusLabel(value: string | null | undefined): string {
  switch (value) {
    case 'applied': return 'Applied to Guard'
    case 'pending': return 'Waiting for Guard'
    case 'error': return 'Apply failed'
    default: return value ? humanizeCode(value) : ''
  }
}

/** One-word guard inspection modes for table rows and summaries. */
export function inspectionModeLabel(value: string | null | undefined): string {
  switch (value) {
    case 'observe': return 'Observe'
    case 'inline': return 'Inline'
    case 'shadow': return 'Shadow'
    case 'fast': return 'Fast'
    case 'strict_response': return 'Strict response'
    default: return value ? humanizeCode(value) : 'Not set'
  }
}

/** Short decoder names for the services table; the form carries the detail. */
export function decoderShortLabel(value: string | null | undefined): string {
  switch (value) {
    case 'raw': return 'Raw bytes'
    case 'utf8': return 'UTF-8 text'
    case 'http': return 'HTTP'
    case 'delimiter': return 'Delimiter frames'
    case 'fixed_size': return 'Fixed-size frames'
    case 'length_prefix': return 'Length-prefixed frames'
    case 'transfer': return 'Bytes read'
    default: return value ? humanizeCode(value) : ''
  }
}

/**
 * What kind of record one captured message is. Prefers the message type,
 * falls back to the decoder that produced it.
 */
export function messageKindLabel(messageType: string, protocolId: string): string {
  switch (messageType) {
    case 'http_request': return 'HTTP request'
    case 'http_response': return 'HTTP response'
    case 'frame': return 'Framed data'
    case 'frame_error': return 'Framing problem'
    case 'byte_summary': return 'Bytes read'
    default: break
  }
  return decoderShortLabel(messageType || protocolId)
}

/** Where a flag in the queue came from (`FlagView.category`). */
export function flagCategoryLabel(value: string | null | undefined): string {
  switch (value) {
    case 'captured': return 'Captured in traffic'
    case 'farm': return 'From a Farm run'
    case 'pasted': return 'Pasted by you'
    case 'unknown': return 'Unrecognized source'
    default: return value ? humanizeCode(value) : 'Unspecified'
  }
}

/** What an operator decided about an unrecognized or captured flag (`triage`). */
export function triageLabel(value: string | null | undefined): string {
  switch (value) {
    case 'own_exposed': return 'Own service exposed'
    case 'dismissed': return 'Dismissed'
    case 'captured': return 'Marked captured'
    default: return value ? humanizeCode(value) : ''
  }
}

/** Plain names for the Flags page sort keys. */
export function flagSortLabel(value: string): string {
  switch (value) {
    case 'created_at': return 'Time found'
    case 'service': return 'Service'
    case 'target': return 'Target'
    case 'state': return 'Sending state'
    case 'category': return 'Source'
    case 'value': return 'Flag text'
    default: return humanizeCode(value)
  }
}

/** Who performed an audited action (`AuditEvent.actor_kind`). */
export function actorKindLabel(value: string | null | undefined): string {
  switch (value) {
    case 'user': return 'Signed-in user'
    case 'cli': return 'CLI'
    case 'system': return 'System'
    case 'core': return 'Core'
    case 'guard': return 'Guard'
    case 'farm': return 'Farm run'
    case 'submitter': return 'Flag submitter'
    default: return value ? humanizeCode(value) : '—'
  }
}

/** Yes/No for raw booleans shown as setting values. */
export function yesNoLabel(value: unknown): string {
  return value === true ? 'Yes' : value === false ? 'No' : String(value ?? '—')
}

/** On/Off for switches shown as setting values. */
export function onOffLabel(value: unknown): string {
  return value === true ? 'On' : value === false ? 'Off' : String(value ?? '—')
}
