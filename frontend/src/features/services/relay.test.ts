import { expect, test } from 'bun:test'
import { relayDraft, relayPayload, validateRelay, type RelayDraft } from './relay'

const relay = (overrides: Partial<RelayDraft> = {}): RelayDraft => ({
  mode: 'relay',
  host: '10.0.0.5',
  port: '8080',
  substitute: 'responses',
  ...overrides,
})

test('a numeric port from a type=number input does not crash validation', () => {
  // Vue's v-model on <input type="number"> yields a number; the form used to
  // throw `TypeError: e.trim is not a function` inside the validation computed.
  expect(() => validateRelay(relay({ port: 8080 }))).not.toThrow()
  expect(validateRelay(relay({ port: 8080 }))).toBe('')
})

test('an empty port blocks saving with a message naming the relay port field', () => {
  const message = validateRelay(relay({ port: '' }))
  expect(message).toBe('Enter the relay port (1–65535)')
})

test('a non-integer or out-of-range port blocks saving with a message naming the field', () => {
  expect(validateRelay(relay({ port: '12.5' }))).toBe('Enter the relay port (1–65535)')
  expect(validateRelay(relay({ port: '0' }))).toBe('The relay port must be between 1 and 65535.')
  expect(validateRelay(relay({ port: '65536' }))).toBe('The relay port must be between 1 and 65535.')
  expect(validateRelay(relay({ port: 'abc' }))).toBe('Enter the relay port (1–65535)')
})

test('an empty host blocks saving with a message naming the relay host field', () => {
  expect(validateRelay(relay({ host: '   ' }))).toBe('Enter the relay destination host.')
})

test('capture in place never validates relay fields', () => {
  expect(validateRelay(relayDraft())).toBe('')
})

test('the payload keeps the relay block with a numeric port for a valid draft', () => {
  expect(relayPayload(relay({ host: ' 10.0.0.5 ' }))).toEqual({
    host: '10.0.0.5',
    port: 8080,
    substitute: 'responses',
  })
  expect(relayPayload(relay({ port: 8443 }))).toEqual({
    host: '10.0.0.5',
    port: 8443,
    substitute: 'responses',
  })
})

test('an invalid relay draft never fabricates a port-0 payload; validation blocks the save', () => {
  expect(relayPayload(relay({ port: '' }))).toBeUndefined()
  expect(relayPayload(relay({ port: '99999' }))).toBeUndefined()
  expect(validateRelay(relay({ port: '' }))).not.toBe('')
})

test('loading a service whose relay port arrives as a number keeps the relay draft', () => {
  const draft = relayDraft({ host: '10.0.0.5', port: 9000, substitute: 'both' })
  expect(draft.mode).toBe('relay')
  expect(validateRelay(draft)).toBe('')
  expect(relayPayload(draft)).toEqual({ host: '10.0.0.5', port: 9000, substitute: 'both' })
})
