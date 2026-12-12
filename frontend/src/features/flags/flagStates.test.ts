import { describe, expect, test } from 'bun:test'
import { flagStateLabel, flagStateOptions } from './flagStates'

describe('flagStates', () => {
  test('maps the underlying queue states to plain operator wording', () => {
    expect(flagStateLabel('queued')).toBe('Waiting to send')
    expect(flagStateLabel('inflight')).toBe('Sending')
    expect(flagStateLabel('accepted')).toBe('Sent')
    expect(flagStateLabel('failed')).toBe('Rejected')
    expect(flagStateLabel('retry')).toBe('Needs review')
    expect(flagStateLabel('quarantined')).toBe('Needs review')
  })

  test('keeps unknown underlying values visible instead of hiding them', () => {
    expect(flagStateLabel('mystery')).toBe('mystery')
    expect(flagStateLabel(null)).toBe('')
    expect(flagStateLabel(undefined)).toBe('')
  })

  test('the filter dropdown shows plain labels for every known state', () => {
    expect(flagStateOptions()).toEqual([
      { value: 'queued', label: 'Waiting to send' },
      { value: 'inflight', label: 'Sending' },
      { value: 'accepted', label: 'Sent' },
      { value: 'failed', label: 'Rejected' },
      { value: 'retry', label: 'Needs review (scheduled retry)' },
      { value: 'quarantined', label: 'Needs review (quarantined)' },
    ])
  })
})
