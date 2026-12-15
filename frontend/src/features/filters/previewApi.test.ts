import { afterEach, beforeEach, describe, expect, test } from 'bun:test'
import { FakeClock } from '../../../tests/helpers/live-socket-harness'
import { draftPreviewRequest, previewDraft, previewSaved, previewVerdict } from './previewApi'
import { createPreviewScheduler } from './previewScheduler'

describe('preview request shapes', () => {
  test('wraps the draft filter with a neutral expected revision', () => {
    const body = draftPreviewRequest({ service_id: 'svc', mode: 'shadow' }, ['f1', 'f2'])
    expect(body).toEqual({
      filter: { service_id: 'svc', mode: 'shadow', expected_revision: 0 },
      flow_ids: ['f1', 'f2'],
    })
  })

  test('draft preview posts to the preview endpoint', async () => {
    const calls: Array<[string, string | undefined, unknown]> = []
    await previewDraft(async (path, method, value) => { calls.push([path, method, value]); return { results: [] } }, { a: 1 }, ['f1'])
    expect(calls[0]).toEqual(['/filters/preview', 'POST', { filter: { a: 1, expected_revision: 0 }, flow_ids: ['f1'] }])
  })

  test('saved-rule preview posts filter_id with a single flow', async () => {
    const calls: Array<[string, string | undefined, unknown]> = []
    await previewSaved(async (path, method, value) => { calls.push([path, method, value]); return { results: [] } }, 'rule-9', 'flow-3')
    expect(calls[0]).toEqual(['/filters/preview', 'POST', { filter_id: 'rule-9', flow_ids: ['flow-3'] }])
  })
})

describe('plain-terms preview verdicts', () => {
  test('unavailable captures are stated honestly, not as results', () => {
    expect(previewVerdict({ state: 'not_retained', matched: false, would_block: false })).toContain('not testable')
    expect(previewVerdict({ state: 'decoder_error', matched: false, would_block: false })).toContain('could not be replayed')
  })

  test('an open stream is not reported as a negative result', () => {
    expect(previewVerdict({ state: 'active', matched: false, would_block: false })).toContain('after it closes')
  })

  test('a match respects Shadow mode', () => {
    expect(previewVerdict({ state: 'complete', matched: true, would_block: false }, 'shadow')).toContain('observe only')
    expect(previewVerdict({ state: 'complete', matched: true, would_block: false }, 'enforce')).toContain('non-blocking action')
  })

  test('a block verdict and partial-capture wording', () => {
    expect(previewVerdict({ state: 'complete', matched: false, would_block: true })).toBe('Would block')
    expect(previewVerdict({ state: 'partial', matched: false, would_block: true })).toBe('Would block · partial capture')
    const incomplete = previewVerdict({ state: 'partial', matched: false, would_block: false })
    expect(incomplete).toContain('Inconclusive')
    expect(incomplete).not.toMatch(/no match|would pass/i)
    expect(previewVerdict({ state: 'complete', matched: false, would_block: false })).toBe('No match · would pass')
  })
})

describe('stale preview scheduling', () => {
  const clock = new FakeClock()
  beforeEach(() => clock.install())
  afterEach(() => clock.uninstall())

  test('only the latest scheduled run survives', async () => {
    const ran: number[] = []
    const scheduler = createPreviewScheduler(async generation => { ran.push(generation) }, 1)
    const stale = scheduler.schedule()
    scheduler.schedule()
    clock.advance(5)
    expect(ran).toHaveLength(1)
    expect(scheduler.isCurrent(stale)).toBe(false)
    expect(scheduler.isCurrent(ran[0])).toBe(true)
    scheduler.dispose()
  })

  test('dispose cancels the pending run', async () => {
    const ran: number[] = []
    const scheduler = createPreviewScheduler(async generation => { ran.push(generation) }, 1)
    scheduler.schedule()
    scheduler.dispose()
    clock.advance(5)
    expect(ran).toHaveLength(0)
  })

  test('dispose invalidates an in-flight generation', async () => {
    let resolveRun: (() => void) | undefined
    const scheduler = createPreviewScheduler(() => new Promise<void>(resolve => { resolveRun = resolve }), 1)
    const generation = scheduler.schedule()
    clock.advance(5)
    scheduler.dispose()
    resolveRun?.()
    expect(scheduler.isCurrent(generation)).toBe(false)
  })
})
