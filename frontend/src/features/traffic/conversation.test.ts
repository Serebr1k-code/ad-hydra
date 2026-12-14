import { expect, test } from 'bun:test'
import { useConversationHistory } from './history'
import { parseStreamSelection } from './streamSelection'

test('opening a closed stream reads the first retained page without following the tail', () => {
  const history = useConversationHistory()
  expect(history.open(undefined, true)).toEqual({ newest_first: false, limit: 100 })
  expect(history.following.value).toBe(false)
  expect(history.open().newest_first).toBe(true)
  expect(history.following.value).toBe(true)
})

test('filter from a text search carries the literal query with the selected service', () => {
  const input = { service_id: 'shop', flow_ids: ['one'], pattern: '/cart?count=2' }
  expect(parseStreamSelection(input)).toEqual(input)
})
import {
  bodySegments,
  bodyText,
  conversationRows,
  deltaLabel,
  flagPreviewSegments,
  hitSegments,
  messageMeta,
  nearBottom,
  pageAnchor,
  rawFallbackText,
  sentLabel,
  sizeLabel,
  streamMode,
  timeLabel,
} from './conversation'
import { messageRows } from './traffic'
import type { Message } from './traffic'

test('historical inspection windows never repeat bytes in the conversation, but direct links still work', () => {
  const rows = messageRows({ items: [
    { message_id: 'p', reason: 'tcp_stream_prefix' },
    { message_id: 'w', reason: 'stream_window' },
    { message_id: 'u', reason: 'complete_datagram' },
  ], next_cursor: null })
  expect(conversationRows(rows).map(row => row.message_id)).toEqual(['p', 'u'])
  expect(conversationRows(rows, 'w')).toEqual(rows)
})
import type { FlagSpan } from './highlight'
import type { SearchItem } from './liveSocket'

function row(overrides: Record<string, unknown>): Message {
  return messageRows({ items: [{ message_id: 'm', protocol_id: 'tcp', ...overrides }], next_cursor: null })[0]!
}

test('raw streams render the decoded conversation instead of the blank bytes mode', () => {
  expect(streamMode('raw')).toBe('decoded')
  expect(streamMode('http')).toBe('decoded')
  expect(streamMode('utf8')).toBe('terminal')
})

test('direction labels are client perspective sent/received', () => {
  expect(sentLabel(1)).toBe('Sent')
  expect(sentLabel(2)).toBe('Received')
  expect(sentLabel(undefined)).toBe('Unknown direction')
})

test('message metadata reports time, delta from the previous message and size', () => {
  const first = row({ occurred_ms: 1_700_000_000_000, direction: 1, original_size: 156 })
  expect(timeLabel(first.occurred_ms)).toBe(new Date(1_700_000_000_000).toISOString().slice(11, 23))
  expect(deltaLabel(first.occurred_ms, undefined)).toBeUndefined()
  const second = row({ occurred_ms: 1_700_000_000_250, direction: 2, wire_bytes: 64 })
  const meta = messageMeta(second, first)
  expect(meta.direction).toBe('Received')
  expect(meta.delta).toBe('+0.250 s')
  expect(meta.size).toBe('64 B')
  const negative = messageMeta(first, second)
  expect(negative.delta).toBe('-0.250 s')
  expect(messageMeta(row({ original_size: 0 }), undefined).size).toBeUndefined()
})

test('body text prefers server display text, then decoded fields, then a readable fallback', () => {
  expect(bodyText(row({ display_text: 'hello' }))).toBe('hello')
  expect(bodyText(row({ fields: { a: { type: 'string', value: 'x' } } }))).toContain('a: x')
  const plain = rawFallbackText(row({}))
  expect(plain).toBe('(No decoded content was retained for this message.)')
  const captured = rawFallbackText(row({ wire_bytes: 512, parse_state: 'final' }))
  expect(captured).toContain('512 bytes were captured')
  expect(captured).toContain('Show bytes')
  const pending = rawFallbackText(row({ parse_state: 'pending' }))
  expect(pending).toContain('parsing progresses')
  const preview = rawFallbackText(row({ preview: 'GET /', parse_state: 'partial' }))
  expect(preview).toBe('GET /')
  const previewTruncated = rawFallbackText(row({ preview: 'GET /', preview_truncated: true }))
  expect(previewTruncated).toBe('GET /\n[preview truncated]')
})

test('flag preview highlighting uses the safe pattern subset and stays escaped text segments', () => {
  const segments = flagPreviewSegments('flag{abc} end', 'flag')
  expect(segments.some(part => part.flag && part.text === 'flag')).toBe(true)
  // Unsafe patterns never highlight anything; the whole string stays one plain segment.
  const unsafe = flagPreviewSegments('flag{abc}', '(a|b)+')
  expect(unsafe).toEqual([{ text: 'flag{abc}', flag: false }])
  // Empty text yields no segments.
  expect(flagPreviewSegments('', 'flag')).toEqual([])
})

test('validated server spans win over the client pattern preview', () => {
  const text = 'x flag{a} y'
  const spans: FlagSpan[] = [[2, 9]]
  const segments = bodySegments(text, spans, 'flag')
  expect(segments).toEqual([{ text: 'x ', flag: false }, { text: 'flag{a}', flag: true }, { text: ' y', flag: false }])
  const fallback = bodySegments(text, [], 'flag')
  expect(fallback.some(part => part.flag && part.text === 'flag')).toBe(true)
})

test('search hit snippets highlight only validated server spans', () => {
  const hit = { kind: 'message', flow_id: 'f', service_id: 's', occurred_ms: 0, snippet: 'abc def', spans: [[0, 3]], flag_spans: [[99, 120]] } as SearchItem
  expect(hitSegments(hit)).toEqual([{ text: 'abc', flag: true }, { text: ' def', flag: false }])
  expect(hitSegments(undefined)).toEqual([])
  expect(hitSegments({ kind: 'message', flow_id: 'f', service_id: 's', occurred_ms: 0, snippet: 'abc' } as SearchItem)).toEqual([{ text: 'abc', flag: false }])
})

test('live follow applies only when the reader is near the bottom', () => {
  const near = { scrollHeight: 1000, scrollTop: 950, clientHeight: 100 } as HTMLElement
  const far = { scrollHeight: 1000, scrollTop: 0, clientHeight: 100 } as HTMLElement
  expect(nearBottom(near)).toBe(true)
  expect(nearBottom(far)).toBe(false)
  expect(nearBottom(undefined)).toBe(true)
})

test('a replaced page scrolls to the focused hit, the top for older pages, else the bottom', () => {
  expect(pageAnchor(undefined, true)).toBe('focused')
  expect(pageAnchor('older', false)).toBe('top')
  expect(pageAnchor('first', false)).toBe('top')
  expect(pageAnchor('newer', false)).toBe('bottom')
  expect(pageAnchor('latest', false)).toBe('bottom')
  expect(pageAnchor(undefined, false)).toBe('bottom')
})
