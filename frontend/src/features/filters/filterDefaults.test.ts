import { describe, expect, test } from 'bun:test'
import {
  actionSupported,
  defaultActionTypeFor,
  defaultModeFor,
  escapeRegex,
} from './filterRow'

const guardObserve = { kind: 'guard', inspection_mode: 'observe' } as const
const guardInline = { kind: 'guard', inspection_mode: 'inline' } as const

describe('defaults for Guard services', () => {
  test('an observe HTTP service starts in Shadow with Alert, not a status block', () => {
    expect(defaultActionTypeFor({ protocol_id: 'http', transport: 'tcp', backend: guardObserve })).toBe('alert')
    expect(defaultModeFor({ protocol_id: 'http', transport: 'tcp', backend: guardObserve })).toBe('shadow')
  })

  test('an observe raw service also starts in Shadow with Alert', () => {
    expect(defaultActionTypeFor({ protocol_id: 'raw', transport: 'tcp', backend: guardObserve })).toBe('alert')
    expect(defaultActionTypeFor({ protocol_id: 'raw', transport: 'udp', backend: guardObserve })).toBe('alert')
    expect(defaultModeFor({ protocol_id: 'raw', transport: 'udp', backend: guardObserve })).toBe('shadow')
  })

  test('an INLINE service keeps Drop packet with Enforce', () => {
    expect(defaultActionTypeFor({ protocol_id: 'http', transport: 'tcp', backend: guardInline })).toBe('drop_packet')
    expect(defaultModeFor({ protocol_id: 'http', transport: 'tcp', backend: guardInline })).toBe('enforce')
  })

  test('legacy services keep the historical defaults', () => {
    expect(defaultActionTypeFor({ protocol_id: 'http', transport: 'tcp' })).toBe('block')
    expect(defaultActionTypeFor({ protocol_id: 'raw', transport: 'tcp' })).toBe('drop_connection')
    expect(defaultActionTypeFor({ protocol_id: 'raw', transport: 'udp' })).toBe('drop_datagram')
    expect(defaultModeFor({ protocol_id: 'http', transport: 'tcp' })).toBe('enforce')
  })
})

describe('actions supported by the selected backends', () => {
  test('Guard services never offer HTTP status, TCP close or UDP drop', () => {
    for (const backend of [guardObserve, guardInline]) {
      expect(actionSupported('block', [backend])).toBe(false)
      expect(actionSupported('drop_connection', [backend])).toBe(false)
      expect(actionSupported('drop_datagram', [backend])).toBe(false)
    }
  })

  test('Guard services support the observe and tag actions', () => {
    expect(actionSupported('alert', [guardObserve])).toBe(true)
    expect(actionSupported('log', [guardObserve])).toBe(true)
    expect(actionSupported('allow', [guardObserve])).toBe(true)
    expect(actionSupported('tag', [guardObserve])).toBe(true)
  })

  test('Drop packet requires every selected service to be INLINE', () => {
    expect(actionSupported('drop_packet', [guardInline])).toBe(true)
    expect(actionSupported('drop_packet', [guardInline, guardObserve])).toBe(false)
  })

  test('legacy services keep every historical action', () => {
    for (const action of ['block', 'drop_connection', 'drop_datagram', 'drop_packet', 'alert']) {
      expect(actionSupported(action, [undefined])).toBe(true)
    }
  })
})

describe('escaping a literal stream selection pattern', () => {
  test('escapes metacharacters so the literal matches verbatim', () => {
    expect(escapeRegex('GET /a.b?x=1')).toBe('GET /a\\.b\\?x=1')
    expect(escapeRegex('a*b[c]{d}(e)f$^g|h\\i')).toBe('a\\*b\\[c\\]\\{d\\}\\(e\\)f\\$\\^g\\|h\\\\i')
    expect(escapeRegex('plain')).toBe('plain')
  })
})
