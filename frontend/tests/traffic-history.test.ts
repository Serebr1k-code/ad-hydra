import { expect, test } from 'bun:test'
import { useConversationHistory, listQuery, useStreamPages } from '../src/features/traffic/history'
import { flowRows, messageRows } from '../src/features/traffic/traffic'
import { updateFlows } from '../src/features/traffic/live'
import type { SearchItem } from '../src/features/traffic/liveSocket'

function messages(...seq: number[]) {
  return messageRows({ items: seq.map(n => ({ message_id: `m${n}`, flow_id: 'a', stream_sequence: n })), next_cursor: null })
}

test('jump to an old hit collects both sides using exclusive sequence cursors, without requiring contiguous IDs', () => {
  const history = useConversationHistory()
  const hit: SearchItem = { kind: 'message', message_id: 'm605', stream_sequence: 605, flow_id: 'a', service_id: 's', occurred_ms: 0, snippet: 'old' }
  expect(history.open(hit)).toMatchObject({ after: 604, newest_first: false })
  expect(history.receive(messages(605, 700), 700)).toMatchObject({ after: 605, newest_first: true })
  history.receive(messages(590, 530), 530)
  expect(history.messages.value.map(m => m.message_id)).toEqual(['m530', 'm590', 'm605', 'm700'])
  expect(history.following.value).toBe(false)
  expect(history.move('older')).toMatchObject({ after: 530, newest_first: true })
  history.receive(messages(510, 507), null)
  expect(history.older.value).toBe(false)
  expect(history.move('newer')).toMatchObject({ after: 510, newest_first: false })
  history.receive(messages(530,590,605,700), null)
  expect(history.newer.value).toBe(false)
  expect(history.older.value).toBe(true)
})

test('First starts at the oldest retained record, while Latest follows new messages', () => {
  const history = useConversationHistory()
  history.open()
  history.receive(messages(998,995), 995)
  expect(history.move('first')).toMatchObject({ after: undefined, newest_first: false })
  history.receive(messages(9,12), 12)
  expect(history.newer.value).toBe(true)
  expect(history.older.value).toBe(false)
  expect(history.following.value).toBe(false)
  expect(history.move('latest').newest_first).toBe(true)
  expect(history.following.value).toBe(true)
})

test('an evicted hit does not silently substitute a different message', () => {
  const history = useConversationHistory()
  history.open({ kind: 'message', message_id: 'm10', stream_sequence: 10, flow_id: 'a', service_id: 's', occurred_ms: 0, snippet: 'gone' })
  history.receive(messages(11), null)
  expect(history.notice.value).toContain('no longer')
  expect(history.messages.value).toHaveLength(0)
  history.open()
  history.receive(messages(42, 39), null)
  expect(history.notice.value).toBe('')
  expect(history.following.value).toBe(true)
})

test('a full live window advances the history cursor when old streams roll off', () => {
  const pages = useStreamPages()
  const rows = flowRows({items: Array.from({length:500}, (_, i) => ({flow_id:`s${i}`, seq: 2000-i*2})), next_cursor:null})
  const updated = updateFlows(rows, {kind:'flow_opened', flow_id:'new',service_id:'s',seq:2002})
  expect(pages.liveCursor(updated, 1002)).toBe(1004)
  expect(pages.liveCursor(updated, null)).toBe(1004)
  expect(pages.liveCursor(rows.slice(0,20), null)).toBeNull()
})

test('manual pause and historical browsing are independent; back reaches previous cursor', () => {
  const pages = useStreamPages()
  pages.paused.value = true
  for (let i=1000; i>=100; i-=100) pages.older(i)
  expect(pages.after.value).toBe(100)
  pages.newer()
  expect(pages.after.value).toBe(200)
  pages.reset()
  expect(pages.after.value).toBeUndefined()
  expect(pages.frozen.value).toBe(true)
  pages.paused.value = false
  expect(pages.frozen.value).toBe(false)
})

test('both packet size bounds, including zero, reach the subscription alongside history filters', () => {
  expect(listQuery('min_packet_bytes=0&max_packet_bytes=33&since_ms=100&has_flag=true')).toMatchObject({
    min_packet_bytes: 0, max_packet_bytes: 33, since_ms: 100, has_flag: true,
  })
})
