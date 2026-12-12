/**
 * Client-side timeouts for hung `messages` / `search` WebSocket requests, and
 * the additive search `mode` plus packet-size subscription fields.
 *
 * After a bounded wait a hung request must surface a retryable timeout error
 * (the existing reconnect/retry path handles it) and a late answer to a
 * superseded or expired request must never be applied.
 */
import { afterAll, beforeEach, expect, test } from 'bun:test'
import { clear, login } from '../src/shared/api/client'
import { openLive, type LiveQuery, type ServerFrame } from '../src/features/traffic/liveSocket'
import {
  FakeClock,
  FakeWebSocket,
  installBrowserGlobals,
  installFetchStub,
  realSetTimeout,
  type FetchCall,
  type SentFrame,
} from './helpers/live-socket-harness'

const query: LiveQuery = { service_id: null, favorite: null, include_blocked: false, newest_first: true, limit: 100 }
const ready = { type: 'ready', protocol: 1, connection_id: 'conn-1', actor: 'analyst', expires_in_ms: 41200, server_time_ms: 0 }

let clock: FakeClock
const fetchCalls: FetchCall[] = []
const originalFetch = globalThis.fetch
let liveHandle: { close(): void } | undefined
let restoreBrowserGlobals: (() => void) | undefined

function socket(): FakeWebSocket {
  const current = FakeWebSocket.last
  if (!current) throw new Error('no socket was opened')
  return current
}

function wire(fake: FakeWebSocket): SentFrame[] {
  return fake.rawSent.map(text => JSON.parse(text) as SentFrame)
}

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) await Promise.resolve()
  await new Promise<void>(resolve => realSetTimeout(resolve, 0))
}

beforeEach(() => {
  FakeWebSocket.reset()
  clock = new FakeClock()
  clock.install()
  installFetchStub(fetchCalls)
  restoreBrowserGlobals = installBrowserGlobals()
  clear()
  void login('analyst', 'secret').then(() => undefined)
})

afterAll(() => {
  liveHandle?.close()
  restoreBrowserGlobals?.()
  clock.uninstall()
  globalThis.fetch = originalFetch
})

async function connected(): Promise<ReturnType<typeof openLive>> {
  await settle()
  const live = openLive({ query, onFrame: () => undefined, onState: () => undefined })
  liveHandle = live
  await settle()
  socket().serverOpen()
  await settle()
  socket().serverSend(ready)
  await settle()
  return live
}

test('a hung messages request times out client-side with a retryable error', async () => {
  const live = await connected()
  const frames: ServerFrame[] = []
  const replacement = openLive({
    query,
    onFrame: frame => frames.push(frame),
    onState: () => undefined,
  })
  liveHandle = replacement
  socket().serverOpen()
  await settle()
  socket().serverSend(ready)
  await settle()

  replacement.messages('flow-1')
  await settle()
  const sent = wire(socket()).find(frame => frame.type === 'messages') as SentFrame
  expect(sent).toBeTruthy()

  clock.advance(10_000)
  const timeout = frames.find(frame => frame.type === 'error')
  expect(timeout?.code).toBe('client_timeout')
  expect(timeout?.retryable).toBe(true)
  expect(timeout?.request_id).toBe(sent.request_id)

  // A late answer for the expired request is dropped.
  const before = frames.length
  socket().serverSend({ type: 'messages_page', request_id: sent.request_id, generation: 1, items: [], next_cursor: null })
  await settle()
  expect(frames.length).toBe(before)
})

test('a hung search request times out client-side with a retryable error', async () => {
  const live = await connected()
  const frames: ServerFrame[] = []
  const replacement = openLive({
    query,
    onFrame: frame => frames.push(frame),
    onState: () => undefined,
  })
  liveHandle = replacement
  socket().serverOpen()
  await settle()
  socket().serverSend(ready)
  await settle()

  const request_id = replacement.search({ q: 'needle', mode: 'hex' })
  await settle()
  const sent = wire(socket()).find(frame => frame.type === 'search') as SentFrame
  expect(sent).toBeTruthy()
  expect(sent.request_id).toBeDefined()
  expect(String(sent.request_id)).toBe(request_id)
  // The search mode reaches the wire.
  expect(sent.mode).toBe('hex')

  clock.advance(15_000)
  const timeout = frames.find(frame => frame.type === 'error')
  expect(timeout?.code).toBe('client_timeout')
  expect(timeout?.retryable).toBe(true)
  expect(timeout?.request_id).toBe(sent.request_id)

  // A late answer for the expired request is dropped.
  const before = frames.length
  socket().serverSend({ type: 'search_page', request_id: sent.request_id, generation: 1, items: [], next_cursor: null, coverage: {} })
  await settle()
  expect(frames.length).toBe(before)
})

test('a late answer to a superseded search is never applied', async () => {
  const live = await connected()
  const frames: ServerFrame[] = []
  const replacement = openLive({
    query,
    onFrame: frame => frames.push(frame),
    onState: () => undefined,
  })
  liveHandle = replacement
  socket().serverOpen()
  await settle()
  socket().serverSend(ready)
  await settle()

  replacement.search({ q: 'first' })
  await settle()
  const first = wire(socket()).filter(frame => frame.type === 'search').at(-1) as SentFrame
  replacement.search({ q: 'second' })
  await settle()
  const second = wire(socket()).filter(frame => frame.type === 'search').at(-1) as SentFrame
  expect(second.request_id).not.toBe(first.request_id)

  socket().serverSend({ type: 'search_page', request_id: first.request_id, generation: 1, items: [{ stale: true }], next_cursor: null, coverage: {} })
  socket().serverSend({ type: 'search_page', request_id: second.request_id, generation: 1, items: [{ fresh: true }], next_cursor: null, coverage: {} })
  await settle()
  const pages = frames.filter(frame => frame.type === 'search_page')
  expect(pages.length).toBe(1)
  expect((pages[0].items as unknown[])[0]).toEqual({ fresh: true })
})

test('subscribe carries the packet-size bounds to the wire', async () => {
  const live = await connected()
  const frames: ServerFrame[] = []
  const replacement = openLive({
    query: { ...query, min_packet_bytes: 200, max_packet_bytes: 600 },
    onFrame: frame => frames.push(frame),
    onState: () => undefined,
  })
  liveHandle = replacement
  socket().serverOpen()
  await settle()
  socket().serverSend(ready)
  await settle()
  const sent = wire(socket()).find(frame => frame.type === 'subscribe') as SentFrame
  expect((sent.query as SentFrame).min_packet_bytes).toBe(200)
  expect((sent.query as SentFrame).max_packet_bytes).toBe(600)
})
