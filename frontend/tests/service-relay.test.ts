import { describe, expect, test } from 'bun:test'
import {
  RELAY_NOTICE,
  RELAY_SUBSTITUTION_OPTIONS,
  relayDraft,
  relayPayload,
  validateRelay,
} from '../src/features/services/relay'

describe('traffic handling draft', () => {
  test('capture in place is the default and sends no relay field', () => {
    const draft = relayDraft()
    expect(draft.mode).toBe('capture')
    expect(relayPayload(draft)).toBeUndefined()
  })

  test('substitution choices are exactly off, responses-only and both', () => {
    expect(RELAY_SUBSTITUTION_OPTIONS.map(option => option.value)).toEqual(['none', 'responses', 'both'])
    expect(RELAY_SUBSTITUTION_OPTIONS[0].label).toBe('Off')
    expect(RELAY_SUBSTITUTION_OPTIONS[1].label).toBe('In responses only')
    expect(RELAY_SUBSTITUTION_OPTIONS[2].label).toBe('In both directions')
  })

  test('a new relay draft defaults to responses-only substitution', () => {
    expect(relayDraft().substitute).toBe('responses')
  })

  test('the form hint keeps the real service on its port', () => {
    // The service port is redirected by a Guard firewall rule; the service
    // itself must not be asked to give up its port.
    expect(RELAY_NOTICE).toContain('firewall rule')
    expect(RELAY_NOTICE).toContain('keep listening')
    expect(RELAY_NOTICE).not.toContain('must not listen')
    expect(RELAY_NOTICE).not.toContain('give up')
  })
})

describe('relay validation', () => {
  test('a valid relay validates cleanly', () => {
    expect(validateRelay({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '8080' })).toBe('')
  })

  test('capture in place needs no destination', () => {
    expect(validateRelay(relayDraft())).toBe('')
  })

  test('relay requires a host and a port in range', () => {
    expect(validateRelay({ ...relayDraft(), mode: 'relay', host: '', port: '8080' })).toContain('host')
    expect(validateRelay({ ...relayDraft(), mode: 'relay', host: 'x'.repeat(254), port: '8080' })).toContain('253')
    expect(validateRelay({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '0' })).toContain('1')
    expect(validateRelay({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '65536' })).toContain('65535')
    expect(validateRelay({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '' })).toContain('port')
    expect(validateRelay({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '80.5' })).toContain('whole number')
  })
})

describe('relay payload', () => {
  test('relay sends exactly the contract shape with a snake_case substitute', () => {
    expect(relayPayload({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '8080', substitute: 'responses' })).toEqual({
      host: '10.0.0.5',
      port: 8080,
      substitute: 'responses',
    })
    expect(relayPayload({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '8080', substitute: 'both' })).toMatchObject({ substitute: 'both' })
    expect(relayPayload({ ...relayDraft(), mode: 'relay', host: '10.0.0.5', port: '8080', substitute: 'none' })).toMatchObject({ substitute: 'none' })
  })

  test('editing an existing relayed service loads its saved values', () => {
    const draft = relayDraft({ host: '192.0.2.9', port: 9000, substitute: 'both' })
    expect(draft).toMatchObject({ mode: 'relay', host: '192.0.2.9', port: '9000', substitute: 'both' })
  })

  test('a stored null or capture state loads as capture in place', () => {
    expect(relayDraft(null).mode).toBe('capture')
    expect(relayDraft({}).mode).toBe('capture')
  })
})
