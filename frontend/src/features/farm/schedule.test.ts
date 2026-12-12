import { describe, expect, test } from 'bun:test'
import {
  intervalHelp,
  intervalRangeHint,
  nextRunEstimate,
  scheduleLabel,
  type ScheduledExploit,
} from './schedule'

const exploit = (over: Partial<ScheduledExploit> = {}): ScheduledExploit => ({
  id: 'toy',
  name: 'toy',
  version: 'v1',
  revision: 0,
  enabled: true,
  manifest: {
    runtime: 'python',
    mode: 'per_target',
    timeout_seconds: 30,
    memory_mib: 64,
    cpu_percent: 50,
    python_packages: [],
  },
  target_ids: [],
  service_id: null,
  team_ids: [],
  interval_seconds: null,
  ...over,
})

describe('schedule', () => {
  test('intervalHelp explains that empty means manual only and names the accepted range', () => {
    expect(intervalHelp()).toBe(
      'Leave empty for manual runs only. Accepted range: 10–86400 seconds. It has no "0 = off" value.',
    )
    expect(intervalRangeHint()).toBe('Accepted range: 10–86400 seconds.')
  })

  test('scheduleLabel humanizes the interval and marks manual exploits', () => {
    expect(scheduleLabel(null)).toBe('Manual only')
    expect(scheduleLabel(undefined)).toBe('Manual only')
    expect(scheduleLabel(0)).toBe('Manual only')
    expect(scheduleLabel(45)).toBe('Every 45s')
    expect(scheduleLabel(300)).toBe('Every 5m')
    expect(scheduleLabel(7200)).toBe('Every 2h')
    expect(scheduleLabel(90000)).toBe('Every 25h')
  })

  test('nextRunEstimate projects the next scheduled run from the last write', () => {
    const now = 10_000
    // No schedule: never due.
    expect(nextRunEstimate(exploit({ interval_seconds: null }), now)).toBeNull()
    expect(nextRunEstimate(exploit({ interval_seconds: 300, enabled: false }), now)).toBeNull()
    // Right after saving, the next run is one interval away.
    const fresh = exploit({ interval_seconds: 300, updated_at: now })
    expect(nextRunEstimate(fresh, now)).toBe(now + 300)
    // Mid-cycle the estimate projects the next multiple, never in the past.
    const stale = exploit({ interval_seconds: 300, updated_at: now - 700 })
    expect(nextRunEstimate(stale, now)).toBe(now - 700 + 900)
    expect(nextRunEstimate(stale, now)).toBeGreaterThan(now)
  })
})
