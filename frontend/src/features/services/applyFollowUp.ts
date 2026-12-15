export interface ApplySnapshot {
  apply_status: string
  apply_error?: string | null
  items: { enabled: boolean; applied_enabled: boolean | null }[]
}

const FOLLOW_UP_MS = 20_000
export const FOLLOW_UP_INTERVAL_MS = 2_000

/** The slow-first-activation fault: any Guard apply/status timeout wording. */
export function isTransientGuardTimeout(error: string | null | undefined): boolean {
  return typeof error === 'string' && /^guard (apply|status) failed: timeout expired\b/i.test(error)
}

export type FollowUpPlan =
  | { action: 'continue'; waitMs: typeof FOLLOW_UP_INTERVAL_MS; followUntil?: number }
  | { action: 'stop'; followUntil: undefined }

/**
 * Decide the next refresh step from the settled snapshot.
 *
 * `followUntil` is the caller's currently running window (ms epoch), if any.
 * Plain pending continues without a window; a transient timeout error starts
 * or continues the bounded window; expiry, a real error, or actual settlement
 * stops the refresh and clears the window.
 */
export function planFollowUp(
  latest: ApplySnapshot,
  followUntil: number | undefined,
  now: number,
): FollowUpPlan {
  // Core also returns applied_enabled=null on rejection. Handle errors first.
  if (latest.apply_status === 'error') {
    if (!isTransientGuardTimeout(latest.apply_error)) return { action: 'stop', followUntil: undefined }
    const window = followUntil ?? now + FOLLOW_UP_MS
    if (now >= window) return { action: 'stop', followUntil: undefined }
    return { action: 'continue', waitMs: FOLLOW_UP_INTERVAL_MS, followUntil: window }
  }
  if (latest.apply_status === 'pending' || latest.items.some(item => item.enabled && item.applied_enabled === null)) {
    return { action: 'continue', waitMs: FOLLOW_UP_INTERVAL_MS, followUntil: undefined }
  }
  return { action: 'stop', followUntil: undefined }
}

/** Plain status line shown while following a slow Guard; the error stays visible above. */
export function timeoutWaitingMessage(): string {
  return 'Guard is slower than usual. Checking again automatically; nothing was resubmitted. (S04)'
}
