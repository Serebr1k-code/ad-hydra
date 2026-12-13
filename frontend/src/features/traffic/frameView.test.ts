import { describe, expect, test } from 'bun:test'
import { frameErrorText, frameView, isFramedMessage } from './frameView'
import { messageRows } from './traffic'

const uint = (value: number | string) => ({ type: 'uint', value: String(value) })
const bytes = (values: number[]) => ({ type: 'bytes', value: values })
const list = (value: unknown[]) => ({ type: 'list', value })
const bool = (value: boolean) => ({ type: 'bool', value })
const str = (value: string) => ({ type: 'string', value })

const row = (fields: Record<string, unknown>, message_type = 'frame') =>
  messageRows({ items: [{ message_id: 'm', direction: 1, message_type, fields }], next_cursor: null })[0]!

describe('isFramedMessage', () => {
  test('framing decoder messages are recognized, utf8 and http are not', () => {
    expect(isFramedMessage(row({ 'frame.count': uint(2) }))).toBe(true)
    expect(isFramedMessage(row({}, 'frame_error'))).toBe(true)
    expect(isFramedMessage(row({ 'utf8.text': str('hello') }, 'text'))).toBe(false)
    expect(isFramedMessage(row({ 'http.method': str('GET') }, 'request'))).toBe(false)
  })
})

describe('frameView facts', () => {
  test('a decoded batch reports frame count and buffered bytes, no raw JSON', () => {
    const view = frameView(
      row({ 'frame.count': uint(3), 'frame.bytes': list([bytes([1, 2]), bytes([3, 4, 5]), bytes([6])]), 'frame.pending_bytes': uint(9) }),
    )!
    expect(view.error).toBeUndefined()
    expect(view.facts).toEqual(['3 frames decoded', '6 bytes of frames', '9 bytes buffered for the next frame'])
    expect(view.facts.join(' ')).not.toContain('{')
  })

  test('singular wording and missing optional fields stay readable', () => {
    const view = frameView(row({ 'frame.count': uint(1), 'frame.bytes': list([bytes([7, 8])]) }))!
    expect(view.facts).toEqual(['1 frame decoded', '2 bytes of frames'])
    expect(frameView(row({}, 'frame_error'))!.error).toBeDefined()
    expect(frameView(row({ 'utf8.text': str('x') }, 'text'))).toBeUndefined()
  })
})

describe('frameErrorText', () => {
  test('an impossible declared length becomes one plain sentence', () => {
    expect(frameErrorText({ 'frame.error': bool(true), 'frame.declared': uint(100000) })).toBe(
      'Frame rejected: declared length too large (100000 bytes). Framing pauses until the stream resets.',
    )
  })

  test('a stream that never completes a frame is explained without a declared length', () => {
    expect(frameErrorText({ 'frame.error': bool(true) })).toBe(
      'Frame rejected: the buffered stream exceeded the maximum frame length. Framing pauses until the stream resets.',
    )
  })

  test('a missing or negative declared length does not render a number', () => {
    expect(frameErrorText({ 'frame.error': bool(true), 'frame.declared': uint(-3) })).not.toContain('-3')
    expect(frameErrorText({})).toBeUndefined()
    expect(frameErrorText({ 'frame.error': bool(false) })).toBeUndefined()
  })
})
