import type { Exploit } from '@/generated/contracts'

/**
 * Schedule wording and next-run estimation for the exploit list. Pure module:
 * the server accepts 10–86400 second intervals (a plain 0 is NOT accepted),
 * so an absent interval means manual-only runs.
 */

// The server validates interval_seconds against this range (farm service).
export const MIN_INTERVAL_SECONDS = 10
export const MAX_INTERVAL_SECONDS = 86400

/** The API also returns `updated_at` even though the generated type omits it. */
export type ScheduledExploit = Exploit & { updated_at?: number }

export function intervalRangeHint(): string {
  return `Accepted range: ${MIN_INTERVAL_SECONDS}–${MAX_INTERVAL_SECONDS} seconds.`
}

export function intervalHelp(): string {
  return `Leave empty for manual runs only. ${intervalRangeHint()} It has no "0 = off" value.`
}

function humanize(seconds: number): string {
  if (seconds % 3600 === 0) return `${seconds / 3600}h`
  if (seconds % 60 === 0) return `${seconds / 60}m`
  return `${seconds}s`
}

export function scheduleLabel(seconds: number | null | undefined): string {
  if (!seconds || seconds <= 0) return 'Manual only'
  return `Every ${humanize(seconds)}`
}

/**
 * Best-effort next due time. The server stores an exact `next_run` but does
 * not expose it in the exploit listing, so the client projects it from the
 * last exploit write: the scheduler sets next_run to write time + interval
 * and advances it after each scheduled run. The result is an estimate that
 * can lag reality after a scheduler backoff.
 */
export function nextRunEstimate(exploit: ScheduledExploit, nowSeconds: number): number | null {
  const interval = exploit.interval_seconds
  if (!interval || interval <= 0 || !exploit.enabled) return null
  const written = exploit.updated_at
  if (written === undefined || written === null) return null
  if (written > nowSeconds) return written + interval
  const missed = Math.max(1, Math.ceil((nowSeconds - written) / interval))
  return written + missed * interval
}
