/**
 * The one shared error-code mapping (TODO §5).
 *
 * The API client keeps the HTTP status and the literal server error code of
 * every failure; this module turns them into one short, readable sentence plus
 * the code. It never renders raw JSON, stack traces, internal paths or SQL:
 * unknown or suspicious server text is replaced by a generic sentence while the
 * code itself stays visible.
 */

import { ApiError } from './client'

export interface ParsedErrorBody {
  message: string
  code?: string
  requestId?: string
}

const DEFAULT_MESSAGE_PREFIX = 'Request failed'

/**
 * Parse a Core error body. Two envelopes exist: the typed
 * `{error:{code,message}}` and the bare `{"error":"<code>"}`. Anything else
 * degrades to the HTTP status line, never to raw JSON.
 */
export function parseErrorBody(body: unknown, status: number, requestId?: string): ParsedErrorBody {
  const message = `${DEFAULT_MESSAGE_PREFIX} (${status})`
  if (!body || typeof body !== 'object') return { message }
  const source = body as Record<string, unknown>
  const id = typeof source.request_id === 'string' && source.request_id !== '' ? source.request_id : requestId
  if (!('error' in source)) return id ? { message, requestId: id } : { message }
  const error = source.error
  if (typeof error === 'string' && error !== '') return { code: error, message, requestId: id }
  if (error && typeof error === 'object') {
    const envelope = error as Record<string, unknown>
    const code = typeof envelope.code === 'string' && envelope.code !== '' ? envelope.code : undefined
    const text = typeof envelope.message === 'string' && envelope.message !== '' ? envelope.message : message
    return { code, message: text, requestId: id }
  }
  return id ? { message, requestId: id } : { message }
}

/** Literal server codes mapped to one operator-facing sentence each. */
export const ERROR_HINTS: Record<string, string> = {
  invalid_request: 'Check the fields and try again.',
  conflict: 'Someone changed this item in the meantime. Reload the page and try again.',
  revision_conflict: 'This item changed since you opened it; reload and try again.',
  not_found: 'This item no longer exists. Reload the page.',
  quota_exhausted: 'A storage or count limit was reached. Remove old items first.',
  rate_limited: 'Too many requests at once. Wait a moment and try again.',
  unavailable: 'Hydra is temporarily unavailable. Try again shortly.',
  request_failed: 'Hydra reported a problem it could not describe. Try again or reload the page.',
  // Guard capability and scope failures: the operator needs the "what to do",
  // not the internal capability vocabulary.
  unsupported_scope: 'Guard watches one service per interface; remove the other service on this interface or use a different port.',
  synchronous_enforcement: 'This action needs Inline blocking; change the service’s blocking strictness to Inline.',
  capability_unsupported: 'This action needs Inline blocking; change the service’s blocking strictness to Inline.',
  unsupported_capability: 'This action needs Inline blocking; change the service’s blocking strictness to Inline.',
  farm_request_failed: 'The farm request could not be completed. Check the entry and try again.',
  flags_request_failed: 'The flag operation could not be completed. Try again.',
  authentication_failed: 'Sign-in failed. Check the user name and password.',
  authentication_unavailable: 'Sign-in is temporarily unavailable. Try again shortly.',
  login_rate_limited: 'Too many failed sign-in attempts. Wait a moment and try again.',
  user_update_failed: 'The account change was not saved. Check the fields and try again.',
  python_program_invalid: 'The Python filter program was rejected. Check it for errors and try again.',
  invalid_relay: 'The relay destination settings are not valid. Check host and port.',
  relay_unavailable: 'The relay listener is not running right now.',
  relay_bind_failed: 'Guard could not open the relay listener port on this host.',
  relay_resolve_failed: 'Guard could not resolve the relay destination address.',
  relay_too_many_listeners: 'Too many relay listeners are configured for this Guard.',
  relay_accept_failed: 'Guard could not accept a connection on the relay listener.',
  relay_recv_failed: 'Relay data transfer failed; the connection was closed.',
  relay_upstream_bind_failed: 'Guard could not open the outgoing relay connection.',
  relay_upstream_connect_failed: 'Guard could not reach the relay destination.',
  relay_upstream_send_failed: 'Relay forwarding failed while writing to the destination.',
}

const GENERIC = ERROR_HINTS.request_failed!

/** The sentence for a known code; `undefined` means the code is unknown. */
export function errorHint(code: string): string | undefined {
  return Object.hasOwn(ERROR_HINTS, code) ? ERROR_HINTS[code] : undefined
}

/** Legacy fallbacks for older servers that send no error code. */
const STATUS_CODES: Record<number, string> = {
  400: 'invalid_request',
  404: 'not_found',
  409: 'conflict',
  422: 'invalid_request',
  429: 'rate_limited',
  502: 'unavailable',
  503: 'unavailable',
  504: 'unavailable',
}

const MESSAGE_CODES: [RegExp, string][] = [
  [/quota|exhaust|limit (?:is |was )?reached|too many (?:entries|versions|runs|files|targets)/i, 'quota_exhausted'],
  [/conflict|revision|idempotency|immutable|already exists|changed/i, 'conflict'],
  [/not (?:found|uploaded|available)|missing|no such|unknown (?:resource|item)/i, 'not_found'],
  [/unavailable|temporarily|try again later|not configured/i, 'unavailable'],
  [/rate|too fast|throttl/i, 'rate_limited'],
]

/** The literal code an operator should see, from the server code or a fallback. */
export function resolveErrorCode(error: Pick<ApiError, 'code' | 'status' | 'message'>): string {
  if (error.code) return error.code
  for (const [pattern, code] of MESSAGE_CODES) if (pattern.test(error.message)) return code
  return STATUS_CODES[error.status] ?? 'request_failed'
}

function isDefaultMessage(error: Pick<ApiError, 'message' | 'status'>): boolean {
  return error.message === '' || error.message === `${DEFAULT_MESSAGE_PREFIX} (${error.status})`
}

/**
 * The generic one-line fallback used by every page that just prints
 * `errorMessage(cause)`: a readable sentence plus the literal code. Server
 * message text is only shown for `invalid_request`, where Core writes the
 * per-field detail for operators.
 */
export function apiErrorText(error: ApiError): string {
  const code = error.code ?? resolveErrorCode(error)
  const hint = errorHint(code)
  const detailValid = !isDefaultMessage(error) && !/[\\<>`{}\n]/.test(error.message)
  const base =
    error.code && code === 'invalid_request' && detailValid ? error.message : hint ?? GENERIC
  const suffix = base.includes(code) ? '' : ` (${code})`
  return `${base}${suffix}${error.requestId ? ` · Reference: ${error.requestId}` : ''}`
}

/**
 * Turns any caught error into one short, human-readable sentence with the
 * error code in parentheses. Local validation messages pass through unchanged.
 *
 * Known codes use their stable hint sentence. The server's own message is only
 * shown where Core writes operator-facing detail per field (`invalid_request`);
 * unknown or suspicious text is replaced by the generic sentence while the
 * code stays visible. `preferHint` forces the hint wording everywhere.
 */
export function errorText(value: unknown, action: string, options: { preferHint?: boolean } = {}): string {
  if (value instanceof ApiError) {
    const code = resolveErrorCode(value)
    const hint = errorHint(code) ?? GENERIC
    const usableMessage =
      !options.preferHint &&
      code === 'invalid_request' &&
      !isDefaultMessage(value) &&
      !/[\\<>`{}\n]/.test(value.message)
    return `Could not ${action} (${code}). ${usableMessage ? value.message : hint}`
  }
  if (value instanceof Error && value.message) return value.message
  if (typeof value === 'string' && value) return value
  return `Could not ${action} (request_failed). ${GENERIC}`
}

/** A known error code mentioned anywhere in a server sentence, for the banner's Details line. */
export function applyErrorCode(applyError: string): string | undefined {
  for (const code of Object.keys(ERROR_HINTS)) {
    if (new RegExp(`\\b${code}\\b`).test(applyError)) return code
  }
  return undefined
}

/** Core may include the full tonic status or just its message. */
export function isTransientGuardTimeout(error: string | null | undefined): boolean {
  return typeof error === 'string' &&
    /^guard (?:apply|status) failed: (?:status: (?:Cancelled|DeadlineExceeded), message: ")?Timeout expired\b/i.test(error)
}

/** One safe operator line for a Guard apply failure; the code stays in the Details line. */
export function applyErrorBanner(applyError: string, revision: number | undefined): string {
  if (isTransientGuardTimeout(applyError)) {
    const change = revision === undefined ? 'the change' : `change ${revision}`
    return `Guard did not confirm ${change} in time. Check its status before retrying. (S04)`
  }
  const prefix = revision === undefined ? 'Guard could not apply the change: ' : `Guard could not apply change ${revision}: `
  const code = applyErrorCode(applyError)
  const hint = code ? errorHint(code) : undefined
  // One line, no raw JSON, markup or internal paths: the same sanitation rule
  // the shared error text uses for server sentences.
  const base = (hint ?? applyError.replace(/\{[^}]*\}/g, ' '))
    .replace(/[\\<>`{}"\n\r]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
  const sentence = /[.!?]$/.test(base) ? base : `${base}.`
  const suffix = code && !sentence.endsWith(`(${code})`) ? ` (${code})` : ''
  return `${prefix}${sentence}${suffix}`
}

/**
 * Split the trailing `· Reference: <id>` off an `apiErrorText` line. Pages show
 * the sentence in the banner and the reference in a collapsed Details line,
 * instead of printing code and reference inline.
 */
export function splitErrorReference(text: string): { sentence: string; reference?: string } {
  const match = /^(.*) · Reference: (\S+)$/.exec(text)
  return match ? { sentence: match[1]!, reference: match[2] } : { sentence: text }
}
