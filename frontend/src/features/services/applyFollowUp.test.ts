import { describe, expect, it } from 'bun:test'
import { isTransientGuardTimeout } from '@/shared/api/errors'
import {
  FOLLOW_UP_INTERVAL_MS,
  planFollowUp,
  timeoutWaitingMessage,
  type ApplySnapshot,
} from './applyFollowUp'

const snapshot = (over: Partial<ApplySnapshot>): ApplySnapshot => ({
  apply_status: 'applied',
  apply_error: null,
  items: [{ enabled: true, applied_enabled: over.apply_status === 'error' ? null : true }],
  ...over,
})

describe('isTransientGuardTimeout', () => {
  it('recognizes the slow first-activation Guard timeout', () => {
    expect(isTransientGuardTimeout('guard apply failed: Timeout expired')).toBe(true)
    expect(isTransientGuardTimeout('Guard apply failed: timeout expired')).toBe(true)
    expect(isTransientGuardTimeout('guard status failed: Timeout expired')).toBe(true)
  })

  it('continues reading after the full gRPC timeout reported by Core', () => {
    const apply_error = 'guard apply failed: status: Cancelled, message: "Timeout expired", details: [], metadata: MetadataMap { headers: {} }'
    const plan = planFollowUp(snapshot({ apply_status: 'error', apply_error }), undefined, 1000)
    expect(plan.action).toBe('continue')
    expect(plan.followUntil).toBeDefined()
  })

  it('does not treat other Guard failures as transient', () => {
    expect(isTransientGuardTimeout('guard apply failed: invalid_scope')).toBe(false)
    expect(isTransientGuardTimeout('relay_bind_failed')).toBe(false)
    expect(isTransientGuardTimeout('invalid timeout setting')).toBe(false)
    expect(isTransientGuardTimeout('guard apply failed: status: Cancelled, message: "invalid timeout setting"')).toBe(false)
    expect(isTransientGuardTimeout('')).toBe(false)
    expect(isTransientGuardTimeout(null)).toBe(false)
    expect(isTransientGuardTimeout(undefined)).toBe(false)
  })
})

describe('planFollowUp', () => {
  it('keeps the existing 2s refresh while the apply is pending', () => {
    const plan = planFollowUp(snapshot({ apply_status: 'pending' }), undefined, 1000)
    expect(plan).toEqual({ action: 'continue', waitMs: FOLLOW_UP_INTERVAL_MS, followUntil: undefined })
  })

  it('keeps refreshing while a service is enabled but not yet applied', () => {
    const plan = planFollowUp(
      snapshot({ items: [{ enabled: true, applied_enabled: null }] }),
      undefined,
      1000,
    )
    expect(plan.action).toBe('continue')
  })

  it('follows a transient Guard timeout error for a bounded window, starting it on first sight', () => {
    const plan = planFollowUp(
      snapshot({ apply_status: 'error', apply_error: 'guard apply failed: Timeout expired' }),
      undefined,
      1000,
    )
    expect(plan.action).toBe('continue')
    if (plan.action !== 'continue') return
    expect(plan.followUntil).toBe(1000 + 20_000)
    expect(plan.waitMs).toBe(FOLLOW_UP_INTERVAL_MS)
  })

  it('keeps an already running follow-up window instead of extending it', () => {
    const plan = planFollowUp(
      snapshot({ apply_status: 'error', apply_error: 'guard apply failed: Timeout expired' }),
      15_000,
      14_000,
    )
    expect(plan).toEqual({ action: 'continue', waitMs: FOLLOW_UP_INTERVAL_MS, followUntil: 15_000 })
  })

  it('stops once the bounded follow-up window has elapsed', () => {
    const plan = planFollowUp(
      snapshot({ apply_status: 'error', apply_error: 'guard apply failed: Timeout expired' }),
      15_000,
      15_500,
    )
    expect(plan).toEqual({ action: 'stop', followUntil: undefined })
  })

  it('stops on a real non-timeout error so it stays visible without polling forever', () => {
    const plan = planFollowUp(
      snapshot({ apply_status: 'error', apply_error: 'guard apply failed: invalid_scope' }),
      undefined,
      1000,
    )
    expect(plan).toEqual({ action: 'stop', followUntil: undefined })
  })

  it('stops and clears the window when the change actually applied', () => {
    const plan = planFollowUp(snapshot({ apply_status: 'applied' }), 15_000, 1000)
    expect(plan).toEqual({ action: 'stop', followUntil: undefined })
  })

  it('stops when everything is off', () => {
    const plan = planFollowUp(snapshot({ items: [{ enabled: false, applied_enabled: false }] }), undefined, 1000)
    expect(plan.action).toBe('stop')
  })
})

describe('timeoutWaitingMessage', () => {
  it('explains the wait in plain words without hiding the error', () => {
    expect(timeoutWaitingMessage()).toContain('slower than usual')
    expect(timeoutWaitingMessage()).toContain('nothing was resubmitted')
    expect(timeoutWaitingMessage()).not.toContain('Timeout expired')
  })
})
