/**
 * Focused regression coverage for the Streams WebSocket client — the gaps left by
 * `live-socket.test.ts` and `hydra-ws-frontend-run1.md`. Same harness, same real
 * `shared/api/client` token lifecycle, only the ambient browser globals are faked.
 *
 * Expected red before the matching production fixes:
 *   1. reconnect while paused -> resume must replay `subscribe` AND the selection
 *      AND send the real `resume` frame (replaying the two frames alone leaves
 *      Core's session paused, so no live events ever arrive).
 *   2. a failed health probe must retry, not leave the socket labelled `retrying` forever.
 *   3. every advanced query field must reach the `subscribe` frame unchanged.
 *   4. a `selected` frame for an out-of-page (closed UDP) flow must be forwarded with
 *      its payload, correlated to the outstanding `select` request and generation.
 *
 * Client frames are asserted from `FakeWebSocket.rawSent` (the exact JSON text
 * `openLive` wrote) rather than from harness bookkeeping, so a frame that never
 * reached the socket cannot satisfy a test.
 *
 * Not covered: "a generic `error` frame must clear the selection loading state"
 * (`TrafficPage.vue:111-115`). There is no component harness in `frontend/` (no
 * `@vue/test-utils`, no jsdom/happy-dom), so mounting `TrafficPage.vue` cannot be
 * proven here. This is an explicit coverage gap — it is NOT tested, not even as a
 * skip counted towards coverage.
 */
import { afterAll, beforeEach, expect, test } from 'bun:test'
import { clear, login } from '../src/shared/api/client'
import { openLive, type LiveQuery } from '../src/features/traffic/liveSocket'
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

/** Frames `openLive` actually serialized onto the socket, in wire order. */
function wire(fake: FakeWebSocket): SentFrame[] {
  return fake.rawSent.map(text => JSON.parse(text) as SentFrame)
}

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) await Promise.resolve()
  await new Promise<void>(resolve => realSetTimeout(resolve, 0))
  for (let i = 0; i < 5; i++) await Promise.resolve()
}

async function connect(overrides: { query?: LiveQuery; health?: () => Promise<boolean> } = {}) {
  const frames: SentFrame[] = []
  const states: string[] = []
  const live = openLive({
    query: overrides.query ?? query,
    health: overrides.health,
    onFrame: (frame: unknown) => frames.push(frame as SentFrame),
    onState: (state: unknown) => states.push(String(state)),
  })
  liveHandle = live
  return { live, frames, states }
}

beforeEach(async () => {
  try { liveHandle?.close() } catch { /* socket may already be closed */ }
  clock?.uninstall()
  FakeWebSocket.reset()
  fetchCalls.length = 0
  clock = new FakeClock()
  clock.install()
  restoreBrowserGlobals = installBrowserGlobals()
  installFetchStub(fetchCalls)
  clear()
  await login('analyst', 'secret')
  liveHandle = undefined
})

afterAll(() => {
  // Restore the browser globals first and unconditionally: a leaked partial `document`
  // breaks every later test file that imports Vue, so the fake clock/fetch restores must
  // still run even if the browser-global cleanup were to throw.
  try {
    restoreBrowserGlobals?.()
  } finally {
    clock.uninstall()
    globalThis.fetch = originalFetch
    clear()
  }
})

test('history paging direction and visibility survive tab suspension and reconnect', async () => {
  const { live } = await connect()
  socket().serverOpen()
  socket().serverSend(ready)
  live.select('a')
  live.pause()
  live.messages('a', 603, 25, { newest_first: true, include_blocked: true })
  live.resume()
  const expected = { flow_id: 'a', after: 603, limit: 25, newest_first: true, include_blocked: true }
  expect(socket().framesOfType('messages').at(-1)).toMatchObject(expected)
  socket().serverClose(1013, 'slow consumer')
  clock.advance(1000)
  socket().serverOpen()
  socket().serverSend(ready)
  expect(socket().framesOfType('messages').at(-1)).toMatchObject(expected)
  live.close()
})

test('superseded search errors do not replace the new query results', async () => {
  const { live, frames } = await connect()
  socket().serverOpen()
  socket().serverSend(ready)
  const old = live.search({ q: 'one' })
  live.search({ q: 'two', flow_id: 'f', scope: 'messages' })
  socket().serverSend({ type: 'error', request_id: old, code: 'invalid_query' })
  expect(frames.filter(frame => frame.type === 'error')).toHaveLength(0)
  live.close()
})

test('resuming after a reconnect that happened while paused replays the query and selection, then sends the real resume frame', async () => {
  const { live, frames } = await connect()
  const first = socket()
  first.serverOpen()
  first.serverSend(ready)
  live.select('flow-1')
  live.pause()
  expect(wire(first).filter(frame => frame.type === 'pause')).toHaveLength(1)

  // Drop the socket while the page is paused (TrafficPage pauses on `document.hidden`
  // and resumes on visibilitychange); the client reconnects on its own.
  first.serverClose(1013, 'slow consumer')
  clock.advance(1000)
  const second = socket()
  expect(second).not.toBe(first)
  second.serverOpen()
  second.serverSend(ready)

  // A paused socket must not fetch a snapshot on `ready`, must not replay the
  // selection, and must not send `resume` behind the page's back: the fresh
  // connection is only re-paused. This is the "hidden, still paused" case — no
  // false positive that the page is live again.
  const pausedTypes = wire(second).map(frame => frame.type)
  expect(pausedTypes).toContain('pause')
  expect(pausedTypes).not.toContain('subscribe')
  expect(pausedTypes).not.toContain('select')
  expect(pausedTypes).not.toContain('resume')
  expect(frames.filter(frame => frame.type === 'snapshot')).toHaveLength(0)

  // ...but resuming on this fresh connection has to re-establish the query and
  // selection AND unpause the server session, otherwise Core has no subscription
  // (answers `error not_subscribed`) or keeps dropping live events as paused.
  live.resume()

  const resumed = wire(second)
  const resumeFrames = resumed.filter(frame => frame.type === 'resume')
  // Exactly one real resume frame: the replay must not emit one per replayed frame.
  expect(resumeFrames).toHaveLength(1)
  expect(resumeFrames[0]?.request_id).toBeString()

  // Order on the wire: subscribe, then select, then resume. Core's `resume`
  // handler needs `session.query` (set by `subscribe`) or it answers
  // `not_subscribed`; `subscribe` itself never clears `session.paused`.
  const subscribeAt = resumed.findIndex(frame => frame.type === 'subscribe')
  const selectAt = resumed.findIndex(frame => frame.type === 'select')
  const resumeAt = resumed.findIndex(frame => frame.type === 'resume')
  expect(subscribeAt).toBeGreaterThanOrEqual(0)
  expect(selectAt).toBeGreaterThan(subscribeAt)
  expect(resumeAt).toBeGreaterThan(selectAt)
  expect(resumed.filter(frame => frame.type === 'subscribe')).toHaveLength(1)

  const subscribe = resumed[subscribeAt]
  expect(subscribe?.query).toEqual(query)
  expect(subscribe?.request_id).toBeString()
  expect(resumed[selectAt]).toMatchObject({ flow_id: "flow-1" })

  // The replayed subscribe snapshot is obsolete: `resume()` repoints `latest.snapshot`
  // at the resume frame's request_id, so a snapshot answered for the subscribe id is
  // ignored rather than applied.
  const resumeId = resumeFrames[0]?.request_id
  expect(resumeId).toBeString()
  second.serverSend({ type: 'snapshot', request_id: subscribe?.request_id, generation: 2, items: [], next_cursor: null, query })
  expect(frames.filter(frame => frame.type === 'snapshot')).toHaveLength(0)

  // Only the resume request_id, at the resume generation, is applied — exactly once.
  second.serverSend({ type: 'snapshot', request_id: resumeId, generation: 3, items: [], next_cursor: null, query })
  const applied = frames.filter(frame => frame.type === 'snapshot')
  expect(applied).toHaveLength(1)
  expect(applied[0]?.request_id).toBe(resumeId)
  expect(wire(second).filter(frame => frame.type === 'subscribe')).toHaveLength(1)

  live.close()
})

test('a failed health probe retries and recovers instead of staying stuck on retrying', async () => {
  let probes = 0
  const health = async (): Promise<boolean> => {
    probes++
    return probes > 1
  }
  const { live, states } = await connect({ health })
  const ws = socket()
  ws.serverOpen()
  ws.serverSend(ready)
  await settle()

  expect(states.at(-1)).toBe('retrying')
  expect(probes).toBe(1)
  expect(ws.closedByClient).toBe(false)

  // Recovery must be probed again on the still-open socket; the UI may not be
  // left saying "Reconnecting live traffic…" while frames keep flowing.
  for (let elapsed = 0; elapsed < 10_000 && !states.includes('live'); elapsed += 500) {
    clock.advance(500)
    await settle()
  }
  expect(probes).toBeGreaterThanOrEqual(2)
  expect(states.at(-1)).toBe('live')
  expect(ws.closedByClient).toBe(false)

  live.close()
})

test('advanced query fields reach the subscribe frame exactly as the page built them', async () => {
  // Mirrors TrafficQuery.vue: every advanced filter the user can set must survive
  // the Streams `subscribe` frame (Core rejects unknown fields, so an absent field
  // is a silently dropped filter).
  const advanced = {
    service_id: 'svc-1',
    favorite: true,
    include_blocked: true,
    newest_first: false,
    limit: 50,
    client_ip: '10.0.0.7',
    transport: 2,
    direction: 1,
    since_ms: 1_700_000_000_000,
    until_ms: 1_700_000_001_000,
    field_path: 'http.status_code',
    field_value: '500',
    matched_rule: 'rule-1',
    has_flag: true,
  } as unknown as LiveQuery
  const { live } = await connect({ query: advanced })
  const ws = socket()
  ws.serverOpen()
  ws.serverSend(ready)

  const subscribe = ws.framesOfType('subscribe').at(-1)
  expect(subscribe).toBeDefined()
  expect(subscribe?.query).toEqual(advanced)

  live.close()
})

test('a selected frame for a closed out-of-page UDP flow is forwarded with request correlation and generation', async () => {
  const { live, frames } = await connect()
  const ws = socket()
  ws.serverOpen()
  ws.serverSend(ready)
  ws.serverSend({ type: 'snapshot', request_id: ws.framesOfType('subscribe').at(-1)?.request_id, generation: 1, items: [], next_cursor: null, query })

  live.select('flow-udp')
  const select = ws.framesOfType('select').at(-1)
  expect(select?.request_id).toBeString()

  const flow = {
    flow_id: 'flow-udp',
    service_id: 'svc-1',
    transport: 2,
    closed: true,
    client: { ip: '10.0.0.7', port: 40000 },
    upstream: { ip: '10.0.0.9', port: 53 },
  }
  ws.serverSend({ type: 'selected', request_id: select?.request_id, generation: 2, flow })
  const selected = frames.filter(frame => frame.type === 'selected')
  expect(selected).toHaveLength(1)
  expect(selected[0]).toMatchObject({ request_id: select?.request_id, generation: 2 })
  expect(selected[0]?.flow).toMatchObject({
    flow_id: 'flow-udp',
    transport: 2,
    closed: true,
    client: { ip: '10.0.0.7', port: 40000 },
    upstream: { ip: '10.0.0.9', port: 53 },
  })

  // A stale generation must not overwrite the newer metadata.
  ws.serverSend({ type: 'selected', request_id: select?.request_id, generation: 1, flow: { ...flow, transport: 1 } })
  expect(frames.filter(frame => frame.type === 'selected')).toHaveLength(1)

  // A frame answering a different in-flight request belongs elsewhere: discard it.
  ws.serverSend({ type: 'selected', request_id: 'someone-else', generation: 3, flow: { flow_id: 'flow-other' } })
  expect(frames.filter(frame => frame.type === 'selected')).toHaveLength(1)

  // The matching request id is still forwarded.
  ws.serverSend({ type: 'selected', request_id: select?.request_id, generation: 3, flow })
  expect(frames.filter(frame => frame.type === 'selected')).toHaveLength(2)

  live.close()
})

test('message timeouts and search errors reach the correct pane during concurrent reads', async () => {
  const { live, frames } = await connect()
  const ws = socket()
  ws.serverOpen()
  ws.serverSend(ready)
  live.select('one')
  live.messages('one')
  const id = live.search({ q: 'sample' })
  clock.advance(10_001)
  ws.serverSend({ type: 'error', request_id: id, code: 'audit_unavailable' })
  const errors = frames.filter(f => f.type === 'error')
  expect(errors.map(f => [f.code, f.requestKind])).toEqual([
    ['client_timeout', 'messages_page'], ['audit_unavailable', 'search_page'],
  ])
})

test('errors for a previous selection cannot replace the current conversation', async () => {
  const { live, frames } = await connect()
  const ws = socket()
  ws.serverOpen()
  ws.serverSend(ready)
  live.select('old')
  live.messages('old')
  const old = wire(ws).filter(f => f.type === 'select' || f.type === 'messages')
  live.select('new')
  live.messages('new')
  for (const f of old) ws.serverSend({type:'error', request_id:f.request_id, code:'flow_unavailable'})
  expect(frames.filter(f => f.type === 'error')).toHaveLength(0)
})

// Task 9 (report V7): Core answers every periodic re-auth with a fresh `ready`
// frame on the SAME connection. That ready is an acknowledgement, not a new
// session: it must not re-subscribe, reset the snapshot or invalidate request ids
// the page is still correlating (V7: the list reset itself every 45 s).
test('reauth_keeps_pages: a repeated ready on the same connection keeps pages and subscriptions', async () => {
  const { live, frames, states } = await connect()
  const ws = socket()
  ws.serverOpen()
  ws.serverSend(ready)
  const subscribe = ws.framesOfType('subscribe').at(-1)
  ws.serverSend({ type: 'snapshot', request_id: subscribe?.request_id, generation: 2, items: [], next_cursor: null, query })
  live.page(5000)
  const firstPage = ws.framesOfType('page').at(-1)
  ws.serverSend({ type: 'flows_page', request_id: firstPage?.request_id, generation: 2, items: [], next_cursor: 9000 })
  expect(frames.filter(frame => frame.type === 'flows_page')).toHaveLength(1)

  clock.advance(45_000)
  await settle()
  expect(ws.framesOfType('auth').length).toBeGreaterThanOrEqual(2)

  // Same connection_id: an in-band re-auth acknowledgement. No re-subscribe.
  ws.serverSend({ ...ready, connection_id: 'conn-1' })
  expect(ws.framesOfType('subscribe')).toHaveLength(1)

  // Earlier request correlation survives; paging continues on the same session.
  live.page(9000)
  const secondPage = ws.framesOfType('page').at(-1)
  ws.serverSend({ type: 'flows_page', request_id: secondPage?.request_id, generation: 2, items: [], next_cursor: null })
  expect(frames.filter(frame => frame.type === 'flows_page')).toHaveLength(2)
  expect(states.at(-1)).toBe('live')

  live.close()
})

// Task 9 (report V8 + R41): a reconnect silently lost the selected conversation —
// the panel stayed empty at `ready`. The new connection must expire stale request
// ids from the dead connection and re-issue the last conversation request exactly once.
test('reconnect_reloads_messages: the conversation is re-requested exactly once after a reconnect', async () => {
  const { live, frames } = await connect()
  const first = socket()
  first.serverOpen()
  first.serverSend(ready)
  live.select('flow-1')
  live.messages('flow-1')
  const initial = first.framesOfType('messages').at(-1)
  expect(initial).toMatchObject({ flow_id: 'flow-1' })

  first.serverClose(1013, 'slow consumer')
  clock.advance(1000)
  const second = socket()
  second.serverOpen()
  second.serverSend(ready)

  // Selection replayed and the conversation reloaded — exactly once, not per frame.
  const reloaded = second.framesOfType('messages')
  expect(reloaded).toHaveLength(1)
  expect(reloaded[0]).toMatchObject({ flow_id: 'flow-1' })

  // Stale request ids from the dead connection are expired: an answer addressed to
  // the old request must not be applied to the new session.
  second.serverSend({ type: 'messages_page', request_id: initial?.request_id, generation: 1, flow_id: 'flow-1', items: [], next_cursor: null })
  expect(frames.filter(frame => frame.type === 'messages_page')).toHaveLength(0)
  // The re-issued request's answer is applied once.
  second.serverSend({ type: 'messages_page', request_id: reloaded[0]?.request_id, generation: 1, flow_id: 'flow-1', items: [], next_cursor: 42 })
  expect(frames.filter(frame => frame.type === 'messages_page')).toHaveLength(1)

  // Deselecting clears the reload memory: a later reconnect must not resurrect it.
  live.select(null)
  second.serverClose(1000)
  clock.advance(1000)
  const third = socket()
  third.serverOpen()
  third.serverSend(ready)
  expect(third.framesOfType('messages')).toHaveLength(0)

  live.close()
})

// COVERAGE GAP — deliberately not executed. `TrafficPage.vue:111-115` maps only
// history_pending/flow_not_found/active_bytes_unavailable/history_unavailable, so a
// generic `query_failed` error leaves `wsSelectionStatus === 'loading'`. Proving that
// needs a real DOM component harness; this repo has neither `@vue/test-utils` nor
// jsdom/happy-dom, and a hand-rolled mount would not be the real SFC lifecycle.
// Kept visible so no report claims this behaviour is covered.
test.skip('generic error frames clear the conversation loading state (needs a component harness)', () => {})
