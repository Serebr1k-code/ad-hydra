import { ApiError } from '@/shared/api/client'

/**
 * Operator-facing error wording for the farm feature. Kept in one small module
 * so another feature can move it to a shared location later without changing
 * call sites.
 */

interface Hint {
  code: string
  hint: string
}

const HINTS: Record<string, Hint> = {
  invalid_request: { code: 'invalid_request', hint: 'Check the fields and try again.' },
  conflict: {
    code: 'conflict',
    hint: 'Someone changed this item in the meantime. Reload the page and try again.',
  },
  not_found: { code: 'not_found', hint: 'This item no longer exists. Reload the page.' },
  quota_exhausted: {
    code: 'quota_exhausted',
    hint: 'A storage or count limit was reached. Remove old items first.',
  },
  rate_limited: {
    code: 'rate_limited',
    hint: 'Too many requests at once. Wait a moment and try again.',
  },
  unavailable: {
    code: 'unavailable',
    hint: 'Hydra is temporarily unavailable. Try again shortly.',
  },
}

const FALLBACK = HINTS.invalid_request
const GENERIC: Hint = {
  code: 'request_failed',
  hint: 'Hydra reported a problem it could not describe. Try again or reload the page.',
}

const MESSAGE_CODES: [RegExp, Hint][] = [
  [/quota|exhaust|limit (?:is |was )?reached|too many (?:entries|versions|runs|files|targets)/i, HINTS.quota_exhausted],
  [/conflict|revision|idempotency|immutable|already exists|changed/i, HINTS.conflict],
  [/not (?:found|uploaded|available)|missing|no such|unknown (?:resource|item)/i, HINTS.not_found],
  [/unavailable|temporarily|try again later|not configured/i, HINTS.unavailable],
  [/rate|too fast|throttl/i, HINTS.rate_limited],
]

function codeFor(error: ApiError): Hint {
  for (const [pattern, hint] of MESSAGE_CODES) if (pattern.test(error.message)) return hint
  switch (error.status) {
    case 400:
    case 422:
      return FALLBACK
    case 404:
      return HINTS.not_found
    case 409:
      return HINTS.conflict
    case 429:
      return HINTS.rate_limited
    case 502:
    case 503:
    case 504:
      return HINTS.unavailable
    default:
      return GENERIC
  }
}

/**
 * Turns any caught error into one short, human-readable sentence that ends
 * with the server's error code in parentheses. Local validation messages are
 * already operator-facing and pass through unchanged.
 */
export function friendlyError(value: unknown, action: string): string {
  if (value instanceof ApiError) return `Could not ${action} (${codeFor(value).code}). ${codeFor(value).hint}`
  if (value instanceof Error && value.message) return value.message
  if (typeof value === 'string' && value) return value
  return `Could not ${action} (${GENERIC.code}). ${GENERIC.hint}`
}
