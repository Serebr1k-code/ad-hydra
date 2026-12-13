/**
 * Rapid second search: the server allows two concurrent searches and the page
 * auto-continues truncated scans, so Core answers `search_busy`
 * (`{"code":"search_busy","retryable":true}`) while a scan is still running.
 *
 * Contract: a retryable `search_busy` is retried automatically after a short
 * bounded delay (300 ms, at most 5 attempts) with a fresh request id; a busy
 * answer to a superseded request schedules nothing; once the budget is
 * exhausted (and for other retryable errors) the client surfaces a readable
 * sentence with the code — never the generic "Streams request failed".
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

async function connected(frames: ServerFrame[]): Promise<ReturnType<typeof openLive>> {
  await settle()
  const live = openLive({ query, onFrame: frame => frames.push(frame), onState: () => undefined })
  liveHandle = live
  await settle()
  socket().serverOpen()
  await settle()
  socket().serverSend(ready)
  await settle()
  return live
}

function busy(requestId: string): void {
  socket().serverSend({ type: 'error', request_id: requestId, code: 'search_busy', message: 'Streams request failed', retryable: true })
}

function searches(): SentFrame[] {
  return wire(socket()).filter(frame => frame.type === 'search')
}

test('a retryable search_busy is retried automatically after 300 ms with a fresh request id', async () => {
  const frames: ServerFrame[] = []
  const live = await connected(frames)

  live.search({ q: 'POST' })
  await settle()
  const first = searches().at(-1) as SentFrame

  busy(String(first.request_id))
  await settle()
  // Nothing surfaces to the page while the bounded retry is pending.
  expect(frames.filter(frame => frame.type === 'error').length).toBe(0)

  clock.advance(300)
  await settle()
  const retried = searches().at(-1) as SentFrame
  expect(searches().length).toBe(2)
  expect(retried.request_id).not.toBe(first.request_id)
  expect(retried.q).toBe('POST')
})

test('after five busy retries the readable sentence with the code surfaces, with a Retry-able error', async () => {
  const frames: ServerFrame[] = []
  const live = await connected(frames)

  live.search({ q: 'POST' })
  await settle()
  let last = searches().at(-1) as SentFrame
  for (let attempt = 0; attempt < 5; attempt++) {
    busy(String(last.request_id))
    clock.advance(300)
    await settle()
    last = searches().at(-1) as SentFrame
  }
  expect(searches().length).toBe(6)

  // The sixth busy answer exhausts the budget: no seventh attempt, and the
  // page receives a readable sentence that carries the code — not the bare
  // generic "Streams request failed".
  busy(String(last.request_id))
  await settle()
  clock.advance(300)
  await settle()
  expect(searches().length).toBe(6)
  const surfaced = frames.filter(frame => frame.type === 'error').at(-1) as unknown as { message?: string; code?: string; retryable?: boolean }
  expect(surfaced.code).toBe('search_busy')
  expect(surfaced.message).toBeTruthy()
  expect(surfaced.message).not.toBe('Streams request failed')
  expect(surfaced.retryable).toBe(true)
})

test('a successful search resets the retry budget', async () => {
  const frames: ServerFrame[] = []
  const live = await connected(frames)

  live.search({ q: 'first' })
  await settle()
  const first = searches().at(-1) as SentFrame
  busy(String(first.request_id))
  clock.advance(300)
  await settle()
  const retried = searches().at(-1) as SentFrame
  socket().serverSend({ type: 'search_page', request_id: retried.request_id, generation: 1, items: [], next_cursor: null, coverage: {} })
  await settle()
  expect(frames.filter(frame => frame.type === 'search_page').length).toBe(1)

  // A fresh search gets a full budget again: five more busy retries.
  live.search({ q: 'second' })
  await settle()
  let last = searches().at(-1) as SentFrame
  for (let attempt = 0; attempt < 5; attempt++) {
    busy(String(last.request_id))
    clock.advance(300)
    await settle()
    last = searches().at(-1) as SentFrame
  }
  expect(searches().filter(frame => frame.q === 'second').length).toBe(6)
})

test('a busy answer to a superseded search schedules no retry', async () => {
  const frames: ServerFrame[] = []
  const live = await connected(frames)

  live.search({ q: 'first' })
  await settle()
  const first = searches().at(-1) as SentFrame
  busy(String(first.request_id))
  await settle()
  // The operator types again before the retry timer fires: the newer search
  // supersedes the busy chain.
  live.search({ q: 'second' })
  await settle()
  const superseding = searches().at(-1) as SentFrame
  const countBefore = searches().length

  clock.advance(300)
  await settle()
  expect(searches().length).toBe(countBefore)

  // A late search_page for the superseded request is never applied.
  socket().serverSend({ type: 'search_page', request_id: first.request_id, generation: 1, items: [{ stale: true }], next_cursor: null, coverage: {} })
  await settle()
  const pages = frames.filter(frame => frame.type === 'search_page')
  expect(pages.length).toBe(0)
  expect(superseding.q).toBe('second')
})

test('other retryable errors surface a readable sentence with the code, never the generic text', async () => {
  const frames: ServerFrame[] = []
  const live = await connected(frames)

  live.search({ q: 'needle' })
  await settle()
  const sent = searches().at(-1) as SentFrame
  socket().serverSend({ type: 'error', request_id: sent.request_id, code: 'search_timeout', message: 'Streams request failed', retryable: true })
  await settle()
  const surfaced = frames.filter(frame => frame.type === 'error').at(-1) as unknown as { message?: string; code?: string; retryable?: boolean }
  expect(surfaced.code).toBe('search_timeout')
  expect(surfaced.message).toBeTruthy()
  expect(surfaced.message).not.toBe('Streams request failed')
})
