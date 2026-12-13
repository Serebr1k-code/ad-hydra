import { expect, test } from 'bun:test'
import { messageRows } from '../src/features/traffic/traffic'
import { bodyText, hitSegments } from '../src/features/traffic/conversation'
import { terminalMessages } from '../src/features/traffic/terminal'

test('a raw record with only protocol metadata in display_text shows the actual exchange', () => {
  const rows = messageRows({ items: [{
    message_id: 'a', direction: 1, protocol_id: 'raw', message_type: 'capture',
    display_text: 'raw\ncapture', preview: 'request\r\n', wire_bytes: 9,
  }], next_cursor: null })
  expect(bodyText(rows[0]!)).toBe('request\r\n')
  expect(terminalMessages(rows, 'both').chunks[0]?.text).toBe('request\r\n')
})

test('UTF-8 exchanges do not include field labels or duplicate string values', () => {
  const rows = messageRows({ items: [{
    message_id: 'b', direction: 2, protocol_id: 'utf8',
    fields: { 'utf8.text': {type: 'string', value: 'ready\n'} },
    display_text: 'ready\n\nready\n\nutf8\ntext',
  }], next_cursor: null })
  expect(bodyText(rows[0]!)).toBe('ready\n')
})

test('focused result marks both search text and a separate flag', () => {
  const parts = hitSegments({kind: 'message', service_id: 'service', flow_id: 'flow', occurred_ms: 0,
    snippet: 'hi TEST42', spans: [[0,2]], flag_spans: [[3,9]]})
  expect(parts.filter(part => part.flag).map(part => part.text)).toEqual(['hi','TEST42'])
})
