import { errorText } from '@/shared/api/errors'

/**
 * Operator-facing error wording for the farm feature.
 *
 * The code -> sentence mapping lives in `@/shared/api/errors` (one shared,
 * tested module). Farm server messages are internal-ish diagnostics, so this
 * wrapper prefers the stable hint wording over the raw server text.
 */
export function friendlyError(value: unknown, action: string): string {
  return errorText(value, action, { preferHint: true })
}
