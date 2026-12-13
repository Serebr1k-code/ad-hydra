import { accessToken, accessTokenFresh, refresh } from '@/shared/api/client'
import { apiBaseUrl } from '@/shared/config/env'
import type { FlagSpan } from './highlight'
import type { Flow, Message } from './traffic'

export type LiveState = 'connecting' | 'live' | 'retrying'

export interface LiveQuery {
  service_id?: string | null
  favorite?: boolean | null
  include_blocked?: boolean
  newest_first?: boolean
  limit?: number
  /** Present for parity with the Core query type; subscribe does not page. */
  after?: number | null
  client_ip?: string | null
  since_ms?: number | null
  until_ms?: number | null
  transport?: number | null
  source_ip?: string | null
  destination_ip?: string | null
  direction?: number | null
  field_path?: string | null
  field_value?: string | null
  matched_rule?: string | null
  has_flag?: boolean | null
  /** Inclusive per-packet original payload bounds; a flow qualifies when one observed packet/datagram satisfies both. */
  min_packet_bytes?: number | null
  max_packet_bytes?: number | null
}

export type SearchScope = 'messages' | 'flows' | 'both'
export type SearchMode = 'text' | 'regex' | 'hex'

export interface SearchQuery {
  q: string
  flow_id?: string
  mode?: SearchMode
  scope?: SearchScope
  service_id?: string | null
  since_ms?: number | null
  until_ms?: number | null
  has_flag?: boolean | null
  after?: string | null
  limit?: number
}

export interface SearchItem {
  kind: string
  flow_id: string
  message_id?: string
  stream_sequence?: number
  service_id: string
  occurred_ms: number
  direction?: number
  protocol_id?: string
  snippet: string
  snippet_truncated?: boolean
  spans?: FlagSpan[]
  flag_spans?: FlagSpan[]
  has_flag?: boolean
  display_text?: string
}

export interface SearchCoverage {
  scanned: number
  truncated: boolean
  continuation: boolean
  undecodable: number
  decoded_only: boolean
  raw_history_searched: boolean
  /** Rows whose retained original bytes were unavailable for byte search. */
  byte_unavailable?: number
  flag_pattern?: string
}

export interface SearchPage {
  items: SearchItem[]
  next_cursor: string | null
  coverage: SearchCoverage
  took_ms?: number
  request_id?: string
}

/** Data injected by TrafficPage into the shared conversation view. */
export interface WorkspaceStreamSource {
  flow?: Flow
  messages: Message[]
  status: 'idle' | 'loading' | 'ready' | 'unavailable'
  messageCursor?: number | null
  onMore?: () => void
  onRefresh?: () => void
  older?: boolean
  newer?: boolean
  following?: boolean
  focusHit?: SearchItem
  historyNotice?: string
  onMove?: (direction: 'older' | 'newer' | 'first' | 'latest') => void
  onFind?: () => void
}

type MessageOptions = { newest_first?: boolean; include_blocked?: boolean }
type MessageRequest = { flowId: string; after?: number; limit: number; options?: MessageOptions }

export interface ReadyFrame { type: 'ready'; protocol?: number; connection_id?: string; actor?: string; expires_in_ms?: number; server_time_ms?: number }
export interface SnapshotFrame { type: 'snapshot'; request_id?: string; generation?: number; items: Array<Record<string, unknown>>; next_cursor?: number | null; query?: LiveQuery }
export interface FlowsPageFrame { type: 'flows_page'; request_id?: string; generation?: number; items: Array<Record<string, unknown>>; next_cursor?: number | null }
export interface MessagesPageFrame { type: 'messages_page'; request_id?: string; generation?: number; flow_id?: string; items: Array<Record<string, unknown>>; next_cursor?: number | null }
export interface FlowFrame { type: 'flow'; request_id?: string; generation?: number; event: Record<string, unknown>; flow?: Record<string, unknown> }
export interface MessageFrame { type: 'message'; request_id?: string; generation?: number; flow_id?: string; event: Record<string, unknown>; display_text?: string; flag_spans?: FlagSpan[] }
/** Additive live capture milestone; merged by message_id + revision, never appended per milestone. */
export interface MessageUpdateFrame { type: 'message_update'; generation?: number; capture_generation?: number; flow_id?: string; message_id?: string; revision?: number; state?: string; direction?: number; prefix_len?: number; body_bytes_seen?: number; has_body_length?: boolean; body_length?: number; preview_mode?: string; preview?: string; preview_offset?: number; preview_truncated?: boolean; entire_parse?: boolean }
export interface CountersFrame { type: 'counters'; generation?: number; flows_open?: number; flows_seen?: number; messages_seen?: number; bytes_c2s?: number; bytes_s2c?: number; sockets?: number; at_ms?: number }
export interface SearchPageFrame extends SearchPage { type: 'search_page'; generation?: number }
export interface LossFrame { type: 'loss'; generation?: number; dropped?: number; reason?: string }
type RequestKind = 'snapshot' | 'flows_page' | 'selected' | 'messages_page' | 'search_page'
export interface ErrorFrame { type: 'error'; request_id?: string; requestKind?: RequestKind; code?: string; message?: string; retryable?: boolean }
export interface ReauthRequiredFrame { type: 'reauth_required'; reason?: string }
/** Core's selection acknowledgement: actual flow metadata for the requested flow. */
export interface SelectedFrame { type: 'selected'; request_id?: string; generation?: number; flow_id?: string; flow?: Record<string, unknown> }
export type ServerFrame = ReadyFrame | SnapshotFrame | FlowsPageFrame | MessagesPageFrame | FlowFrame | MessageFrame | MessageUpdateFrame | CountersFrame | SearchPageFrame | LossFrame | ErrorFrame | ReauthRequiredFrame | SelectedFrame

export interface OpenLiveOptions {
  query: LiveQuery
  onFrame: (frame: ServerFrame) => void
  onState: (state: LiveState) => void
  /** User-safe close reason for the existing live-status line. */
  onNotice?: (text: string) => void
  /** Optional Core reachability probe; live state is withheld until it succeeds. */
  health?: () => Promise<boolean>
}

export interface LiveSocket {
  subscribe(query?: LiveQuery): void
  page(after: number, limit?: number): void
  select(flowId: string | null): void
  messages(flowId: string, after?: number, limit?: number, options?: MessageOptions): void
  search(query: SearchQuery): string
  resync(): void
  pause(): void
  resume(): void
  close(): void
}

const REAUTH_MS = 45_000
const AUTH_DEADLINE_MS = 5_000
const MIN_BACKOFF_MS = 1_000
const MAX_BACKOFF_MS = 5_000
const MAX_FRAME_CHARS = 2 * 1024 * 1024
/** Client-side bound for a hung request; the server keeps its own budgets. */
const MESSAGES_TIMEOUT_MS = 10_000
/** Search may take longer server-side (bounded scan + job timeout). */
const SEARCH_TIMEOUT_MS = 15_000
/** A retryable `search_busy` is retried automatically after this delay. */
export const SEARCH_BUSY_RETRY_MS = 300
/** At most this many automatic `search_busy` retries per search, then surface. */
export const MAX_SEARCH_BUSY_RETRIES = 5

/**
 * User-safe meaning for a server error frame's code. Core's wire message is a
 * generic "Streams request failed"; the sentence the page shows comes from
 * here, and the page appends the short code and a Retry action.
 */
export function errorCodeText(code: string | undefined, retryable?: boolean): string {
  switch (code) {
    case 'search_busy': return 'The search engine is busy with another search; it was retried automatically and is still busy.'
    case 'search_timeout': return 'The search took too long and was stopped; retry it.'
    case 'client_timeout': return 'The request timed out. Please retry.'
    case 'invalid_query': return 'The search query was rejected as invalid; shorten it or use a simpler pattern.'
    case 'search_failed': return 'The search failed; retry it.'
    case 'audit_unavailable': return 'The result could not be recorded in the audit log, so it is withheld; retry shortly.'
    case 'not_subscribed': return 'The live subscription is not active yet; retry in a moment.'
    default: return retryable ? 'The live traffic request failed; retry it.' : 'The live traffic request failed.'
  }
}


/** http(s) API base -> ws(s) socket URL; the access token is never part of this URL. */
export function socketUrl(base = apiBaseUrl): string {
  const origin = typeof location === 'undefined' ? 'http://localhost' : location.origin
  const resolved = new URL(base || '/api', origin)
  const protocol = resolved.protocol === 'https:' ? 'wss:' : 'ws:'
  const path = `${resolved.pathname.replace(/\/+$/, '')}/v1/traffic/events/socket`
  return `${protocol}//${resolved.host}${path}`
}

export function backoffDelay(attempt: number): number {
  return Math.min(MAX_BACKOFF_MS, MIN_BACKOFF_MS * 2 ** Math.min(Math.max(attempt, 0), 3))
}

/** User-safe meaning for the protocol's close codes. */
export function closeCodeText(code: number): string {
  switch (code) {
    case 4400: return 'Invalid live frame.'
    case 4401: return 'Live authentication expired or was revoked.'
    case 4403: return 'Live connection origin was rejected.'
    case 4429: return 'Too many live connections for this account.'
    case 1013: return 'Live connection fell behind; reconnecting.'
    default: return 'Live connection closed; reconnecting.'
  }
}

export function newRequestId(): string {
  return typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function' ? crypto.randomUUID() : `r-${Date.now()}-${Math.random().toString(16).slice(2, 10)}`
}

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {}
}

function number(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}

function boolean(value: unknown): boolean | undefined {
  return typeof value === 'boolean' ? value : undefined
}

/** Parse one server text frame into the typed union, or undefined for malformed input. */
export function parseServerFrame(data: unknown): ServerFrame | undefined {
  if (typeof data !== 'string' || !data || data.length > MAX_FRAME_CHARS) return undefined
  let parsed: unknown
  try { parsed = JSON.parse(data) } catch { return undefined }
  const frame = record(parsed)
  const type = frame.type
  if (typeof type !== 'string') return undefined
  switch (type) {
    case 'ready':
      return { type, protocol: number(frame.protocol), connection_id: typeof frame.connection_id === 'string' ? frame.connection_id : undefined, actor: typeof frame.actor === 'string' ? frame.actor : undefined, expires_in_ms: number(frame.expires_in_ms), server_time_ms: number(frame.server_time_ms) }
    case 'snapshot':
      return { type, request_id: typeof frame.request_id === 'string' ? frame.request_id : undefined, generation: number(frame.generation), items: Array.isArray(frame.items) ? frame.items.map(record) : [], next_cursor: typeof frame.next_cursor === 'number' ? frame.next_cursor : null, query: record(frame.query) as unknown as LiveQuery }
    case 'flows_page':
    case 'messages_page':
      return { type, request_id: typeof frame.request_id === 'string' ? frame.request_id : undefined, generation: number(frame.generation), flow_id: typeof frame.flow_id === 'string' ? frame.flow_id : undefined, items: Array.isArray(frame.items) ? frame.items.map(record) : [], next_cursor: typeof frame.next_cursor === 'number' ? frame.next_cursor : null }
    case 'flow':
      return { type, request_id: typeof frame.request_id === 'string' ? frame.request_id : undefined, generation: number(frame.generation), event: record(frame.event), flow: Object.keys(record(frame.flow)).length ? record(frame.flow) : undefined }
    case 'message':
      return { type, request_id: typeof frame.request_id === 'string' ? frame.request_id : undefined, generation: number(frame.generation), flow_id: typeof frame.flow_id === 'string' ? frame.flow_id : undefined, event: record(frame.event), display_text: typeof frame.display_text === 'string' ? frame.display_text : undefined, flag_spans: Array.isArray(frame.flag_spans) ? frame.flag_spans.filter((item): item is FlagSpan => Array.isArray(item) && item.length === 2 && typeof item[0] === 'number' && typeof item[1] === 'number') : undefined }
    case 'message_update':
      return {
        type,
        // Session/selection generation: still used by the socket's own stale-frame guard.
        generation: number(frame.generation),
        // Exact capture-store generation: the only value allowed into the body-fetch guard.
        capture_generation: number(frame.capture_generation),
        flow_id: typeof frame.flow_id === 'string' ? frame.flow_id : undefined,
        message_id: typeof frame.message_id === 'string' ? frame.message_id : undefined,
        revision: number(frame.revision),
        state: typeof frame.state === 'string' ? frame.state : undefined,
        direction: number(frame.direction),
        prefix_len: number(frame.prefix_len),
        body_bytes_seen: number(frame.body_bytes_seen),
        has_body_length: boolean(frame.has_body_length),
        body_length: number(frame.body_length),
        preview_mode: typeof frame.preview_mode === 'string' ? frame.preview_mode : undefined,
        preview: typeof frame.preview === 'string' ? frame.preview : undefined,
        preview_offset: number(frame.preview_offset),
        preview_truncated: boolean(frame.preview_truncated),
        entire_parse: boolean(frame.entire_parse),
      }
    case 'counters':
      return { type, generation: number(frame.generation), flows_open: number(frame.flows_open), flows_seen: number(frame.flows_seen), messages_seen: number(frame.messages_seen), bytes_c2s: number(frame.bytes_c2s), bytes_s2c: number(frame.bytes_s2c), sockets: number(frame.sockets), at_ms: number(frame.at_ms) }
    case 'search_page':
      return { type, request_id: typeof frame.request_id === 'string' ? frame.request_id : undefined, generation: number(frame.generation), items: Array.isArray(frame.items) ? frame.items.map(record) as unknown as SearchItem[] : [], next_cursor: typeof frame.next_cursor === 'string' ? frame.next_cursor : null, coverage: record(frame.coverage) as unknown as SearchCoverage, took_ms: number(frame.took_ms) }
    case 'loss':
      return { type, generation: number(frame.generation), dropped: number(frame.dropped), reason: typeof frame.reason === 'string' ? frame.reason : undefined }
    case 'error':
      return { type, request_id: typeof frame.request_id === 'string' ? frame.request_id : undefined, code: typeof frame.code === 'string' ? frame.code : undefined, message: typeof frame.message === 'string' ? frame.message : undefined, retryable: boolean(frame.retryable) }
    case 'reauth_required':
      return { type, reason: typeof frame.reason === 'string' ? frame.reason : undefined }
    case 'selected':
      return { type, request_id: typeof frame.request_id === 'string' ? frame.request_id : undefined, generation: number(frame.generation), flow_id: typeof frame.flow_id === 'string' ? frame.flow_id : undefined, flow: Object.keys(record(frame.flow)).length ? record(frame.flow) : undefined }
    default:
      return undefined
  }
}

/**
 * One page-scoped socket. Auth is in-band, re-auth runs every 45 s (< 50 s), and the
 * token never appears in the URL, headers or logs. Reconnect backoff is bounded 1–5 s
 * and re-subscribes the current query plus the selected flow.
 */
export function openLive(opts: OpenLiveOptions): LiveSocket {
  let socket: WebSocket | undefined
  let closed = false
  let ready = false
  let paused = false
  let generation = 0
  let selectionGeneration = -1
  let attempts = 0
  let connection = 0
  let query: LiveQuery = { ...opts.query }
  let selected: { id: string } | null = null
  let needsSubscribe = false
  let needsSelect = false
  let needsDeselect = false
  let subscribed = false
  let pendingMessages: (MessageRequest & { requestId: string }) | null = null
  /** Last conversation request, re-issued exactly once when a fresh connection becomes ready (V8/R41). */
  let lastMessages: MessageRequest | null = null
  /** The last search request; a retryable `search_busy` re-sends it verbatim. */
  let lastSearch: SearchQuery | null = null
  /** Automatic `search_busy` retries used by the current search chain. */
  let searchBusyRetries = 0
  let searchBusyTimer: ReturnType<typeof setTimeout> | undefined
  /** connection_id of the currently live server session; distinguishes re-auth acks from new sessions. */
  let connectionId: string | undefined
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined
  let reauthTimer: ReturnType<typeof setTimeout> | undefined
  let authDeadline: ReturnType<typeof setTimeout> | undefined
  let healthTimer: ReturnType<typeof setTimeout> | undefined
  let healthAttempts = 0
  const latest = new Map<RequestKind, string>()
  /** Request ids whose client-side timeout already fired; late answers are dropped. */
  const expired = new Set<string>()
  /** One bounded waiter per request kind; superseding a request clears its waiter. */
  const requestTimers = new Map<string, ReturnType<typeof setTimeout>>()
  const timerKinds = new Map<string, string>()

  function clearRequestTimer(kind: string): void {
    const timer = requestTimers.get(kind)
    if (timer !== undefined) {
      clearTimeout(timer)
      requestTimers.delete(kind)
      for (const [requestId, mapped] of timerKinds) {
        if (mapped === kind) timerKinds.delete(requestId)
      }
    }
  }

  function clearRequestTimerFor(requestId: string): void {
    const kind = timerKinds.get(requestId)
    if (kind !== undefined) clearRequestTimer(kind)
  }

  /**
   * Arm the client-side timeout for one page-scoped request. A request that
   * never answers surfaces a retryable `client_timeout` error — the existing
   * reconnect/retry path handles it — and its request id is expired so a late
   * answer can never be applied to a superseded or hung request.
   */
  function expire(id: string) {
    expired.add(id)
    if (expired.size > 256) expired.delete(expired.values().next().value!)
  }

  function track(kind: RequestKind, id: string) {
    const previous = latest.get(kind)
    if (previous && previous !== id) expire(previous)
    latest.set(kind, id)
  }

  function armRequestTimeout(kind: RequestKind, requestId: string, ms: number): void {
    clearRequestTimer(kind)
    requestTimers.set(
      kind,
      setTimeout(() => {
        requestTimers.delete(kind)
        for (const [requestId, mapped] of timerKinds) {
          if (mapped === kind) timerKinds.delete(requestId)
        }
        if (latest.get(kind) === requestId) latest.delete(kind)
        expire(requestId)
        opts.onFrame({
          type: 'error',
          requestKind: kind,
          request_id: requestId,
          code: 'client_timeout',
          message: errorCodeText('client_timeout'),
          retryable: true,
        })
      }, ms),
    )
    timerKinds.set(requestId, kind)
  }

  function send(frame: Record<string, unknown>): void {
    if (!socket || socket.readyState !== WebSocket.OPEN) return
    socket.send(JSON.stringify(frame))
  }

  /** One search request on the wire: fresh request id, armed client timeout. */
  function sendSearchRequest(value: SearchQuery): string {
    const request_id = newRequestId()
    track('search_page', request_id)
    armRequestTimeout('search_page', request_id, SEARCH_TIMEOUT_MS)
    send({ type: 'search', request_id, ...value })
    return request_id
  }

  function sendAuth(): void {
    if (closed) return
    const token = accessToken()
    if (!token) {
      void refresh().then(() => sendAuth()).catch(() => undefined)
      return
    }
    send({ type: 'auth', request_id: newRequestId(), token })
  }

  function sendSubscribe(): void {
    const request_id = newRequestId()
    track('snapshot', request_id)
    subscribed = true
    needsSubscribe = false
    send({ type: 'subscribe', request_id, query })
  }

  function sendSelectFrame(flowId: string | null): void {
    const request_id = newRequestId()
    track('selected', request_id)
    selectionGeneration = -1
    send({ type: 'select', request_id, flow_id: flowId })
  }

  function flushPendingMessages(): boolean {
    if (!pendingMessages) return false
    const pending = pendingMessages
    pendingMessages = null
    track('messages_page', pending.requestId)
    armRequestTimeout('messages_page', pending.requestId, MESSAGES_TIMEOUT_MS)
    send({ type: 'messages', request_id: pending.requestId, flow_id: pending.flowId, after: pending.after ?? null, limit: pending.limit, ...pending.options })
    return true
  }

  /** Re-issue the last conversation request on a fresh server session, once. */
  function resendMessages(): void {
    if (!lastMessages) return
    const request_id = newRequestId()
    track('messages_page', request_id)
    armRequestTimeout('messages_page', request_id, MESSAGES_TIMEOUT_MS)
    send({ type: 'messages', request_id, flow_id: lastMessages.flowId, after: lastMessages.after ?? null, limit: lastMessages.limit, ...lastMessages.options })
  }

  function scheduleReauth(): void {
    clearTimeout(reauthTimer)
    reauthTimer = setTimeout(() => {
      if (closed) return
      if (socket?.readyState === WebSocket.OPEN) {
        if (accessTokenFresh()) sendAuth()
        else void refresh().then(sendAuth).catch(() => undefined)
        scheduleReauth()
      }
    }, REAUTH_MS)
  }

  function clearTimers(): void {
    clearTimeout(reconnectTimer); clearTimeout(reauthTimer); clearTimeout(authDeadline); clearTimeout(healthTimer)
    reconnectTimer = reauthTimer = authDeadline = healthTimer = undefined
  }

  function scheduleReconnect(): void {
    if (closed || reconnectTimer) return
    const delay = backoffDelay(attempts++)
    opts.onState('retrying')
    reconnectTimer = setTimeout(() => { reconnectTimer = undefined; connect() }, delay)
  }

  /** Health is re-probed with bounded backoff instead of leaving "retrying" stuck forever. */
  function scheduleHealthRecheck(): void {
    if (closed || !ready || healthTimer) return
    opts.onState('retrying')
    const delay = backoffDelay(healthAttempts++)
    healthTimer = setTimeout(() => { healthTimer = undefined; checkHealth() }, delay)
  }

  function checkHealth(): void {
    if (closed || !ready) return
    if (!opts.health) { opts.onState('live'); return }
    void opts.health().then(ok => {
      if (closed || !ready) return
      if (ok) { healthAttempts = 0; opts.onState('live') }
      else scheduleHealthRecheck()
    }).catch(() => { if (!closed && ready) scheduleHealthRecheck() })
  }

  function onReady(): void {
    ready = true
    attempts = 0
    healthAttempts = 0
    clearTimeout(authDeadline); authDeadline = undefined
    checkHealth()
    if (paused) {
      // A snapshot must be requested again after resume; the fresh server session has no query.
      needsSubscribe = true
      send({ type: 'pause' })
    }
    else {
      sendSubscribe()
      if (selected) sendSelectFrame(selected.id)
      if (!flushPendingMessages()) resendMessages()
    }
  }

  function handleFrame(frame: ServerFrame): void {
    if (frame.type === 'ready') {
      // A repeated ready on the still-open connection with the same session id is
      // the periodic re-auth acknowledgement (V7): it must not re-subscribe, reset
      // the snapshot or invalidate request ids the page is still correlating.
      const sameConnection = ready && (frame.connection_id === undefined || frame.connection_id === connectionId)
      if (sameConnection) { opts.onFrame(frame); return }
      connectionId = frame.connection_id
      onReady()
      opts.onFrame(frame)
      return
    }
    const frameGeneration = 'generation' in frame ? frame.generation : undefined
    if (frame.type === 'snapshot') {
      if (frameGeneration !== undefined) {
        if (generation > 0 && frameGeneration <= generation) return
        generation = frameGeneration
      }
    } else if (frameGeneration !== undefined && generation > 0 && frameGeneration < generation) {
      return
    }
    const key = frame.type === 'snapshot' ? 'snapshot' : frame.type === 'flows_page' ? 'flows_page' : frame.type === 'messages_page' ? 'messages_page' : frame.type === 'search_page' ? 'search_page' : frame.type === 'selected' ? 'selected' : undefined
    // A request whose client-side timeout fired is expired: even a late answer
    // that would pass correlation must never be applied.
    const frameRequestId = 'request_id' in frame ? frame.request_id : undefined
    if (frameRequestId && expired.has(frameRequestId)) return
    if (key && frameRequestId) {
      const expected = latest.get(key)
      if (expected && expected !== frameRequestId) return
      if (expected === frameRequestId) {
        // The outstanding request answered: its waiter is no longer needed.
        clearRequestTimer(key)
        if (key === 'search_page') {
          // A real page cancels any pending busy retry and restores the
          // full retry budget for the next search.
          clearTimeout(searchBusyTimer); searchBusyTimer = undefined
          searchBusyRetries = 0
        }
      }
    }
    if (frame.type === 'error' && frame.code === 'search_busy' && frame.retryable && frameRequestId) {
      const superseded = latest.get('search_page') !== undefined && frameRequestId !== latest.get('search_page')
      if (!superseded && lastSearch && searchBusyRetries < MAX_SEARCH_BUSY_RETRIES) {
        // Bounded automatic retry: the still-current search is re-sent after
        // a short delay with a fresh request id (which supersedes the busy
        // one). Nothing surfaces to the page while the retry is pending.
        searchBusyRetries++
        clearRequestTimer('search_page')
        clearTimeout(searchBusyTimer)
        searchBusyTimer = setTimeout(() => {
          searchBusyTimer = undefined
          if (closed || !ready || paused || !lastSearch) return
          sendSearchRequest(lastSearch)
        }, SEARCH_BUSY_RETRY_MS)
        return
      }
      // Budget exhausted (or nothing retryable left): surface a readable
      // sentence with the code and keep the retryable flag for the page's
      // Retry action.
      frame.message = errorCodeText(frame.code, frame.retryable)
    } else if (frame.type === 'error' && frame.message === 'Streams request failed') {
      // Every Core error frame carries the same generic message; the readable
      // sentence comes from the code.
      frame.message = errorCodeText(frame.code, frame.retryable)
    }
    if (frame.type === 'selected' && frameGeneration !== undefined) {
      // Bound to the matching select request id; a stale generation must not overwrite newer metadata.
      if (frameGeneration <= selectionGeneration) return
      selectionGeneration = frameGeneration
    }
    if (frame.type === 'reauth_required') {
      void refresh().then(sendAuth).catch(() => undefined)
    }
    if (frame.type === 'error' && frame.request_id) {
      // A server-side answer (including an error) completes the request.
      for (const [kind, id] of latest) {
        if (id === frame.request_id) frame.requestKind = kind
      }
      clearRequestTimerFor(frame.request_id)
    }
    if (frame.type === 'loss' && !paused) {
      const request_id = newRequestId()
      track('snapshot', request_id)
      send({ type: 'resync', request_id, reason: frame.reason ?? 'loss' })
    }
    opts.onFrame(frame)
  }

  function connect(): void {
    if (closed) return
    opts.onState('connecting')
    const start = () => {
      if (closed) return
      generation = 0
      selectionGeneration = -1
      subscribed = false
      // Requests in flight on the dead connection are expired: a late answer
      // addressed to an old request id must never be applied to the new session.
      latest.clear()
      for (const kind of [...requestTimers.keys()]) clearRequestTimer(kind)
      expired.clear()
      let ws: WebSocket
      try { ws = new WebSocket(socketUrl(), ['hydra.traffic.v1']) } catch { scheduleReconnect(); return }
      socket = ws
      const mine = ++connection
      ws.onopen = () => {
        if (closed || mine !== connection) { ws.close(1000); return }
        sendAuth()
        authDeadline = setTimeout(() => { if (!ready && mine === connection) ws.close(4401) }, AUTH_DEADLINE_MS)
        scheduleReauth()
      }
      ws.onmessage = event => {
        if (closed || mine !== connection) return
        const frame = parseServerFrame(event.data)
        if (!frame) return
        handleFrame(frame)
      }
      ws.onerror = () => undefined
      ws.onclose = (event: CloseEvent) => {
        if (mine !== connection) return
        ready = false
        subscribed = false
        socket = undefined
        clearTimers()
        // A pending busy retry belongs to the dead connection: the page's
        // timeout/error state owns recovery from here.
        clearTimeout(searchBusyTimer); searchBusyTimer = undefined
        if (!closed) {
          const code = event?.code ?? 1006
          if (code !== 1000 && code !== 1005) opts.onNotice?.(closeCodeText(code))
          scheduleReconnect()
        }
      }
    }
    if (accessTokenFresh()) start()
    else void refresh().then(start).catch(start)
  }

  connect()

  return {
    subscribe(next) { if (next) query = { ...next }; if (ready && !paused) sendSubscribe(); else needsSubscribe = true },
    page(after, limit = 100) { const request_id = newRequestId(); track('flows_page', request_id); send({ type: 'page', request_id, after, limit }) },
    select(flowId) {
      selected = flowId ? { id: flowId } : null
      if (lastMessages?.flowId !== flowId) {
        const old = latest.get('messages_page')
        if (old) expire(old)
        lastMessages = null
        pendingMessages = null
        clearRequestTimer('messages_page')
      }
      if (paused) {
        needsSelect = flowId !== null
        needsDeselect = flowId === null
        return
      }
      needsSelect = false
      needsDeselect = false
      sendSelectFrame(flowId)
    },
    messages(flowId, after, limit = 100, options) {
      const request_id = newRequestId(); track('messages_page', request_id)
      lastMessages = { flowId, after, limit, options }
      if (paused) { pendingMessages = { ...lastMessages, requestId: request_id }; return }
      armRequestTimeout('messages_page', request_id, MESSAGES_TIMEOUT_MS)
      send({ type: 'messages', request_id, flow_id: flowId, after: after ?? null, limit, ...options })
    },
    search(value) {
      // A new user search cancels any pending busy retry and starts with a
      // full retry budget.
      clearTimeout(searchBusyTimer); searchBusyTimer = undefined
      searchBusyRetries = 0
      lastSearch = { ...value, after: value.after ?? null }
      return sendSearchRequest(lastSearch)
    },
    resync() { const request_id = newRequestId(); track('snapshot', request_id); send({ type: 'resync', request_id, reason: 'loss' }) },
    pause() { paused = true; send({ type: 'pause' }) },
    resume() {
      // A reconnect while paused sends `pause` to the fresh Core session, and
      // `subscribe` never clears that flag: only a `resume` frame does. Replay
      // the subscription first (Core's ResumeFrame carries no query and would
      // answer `not_subscribed`), then resume so Core unpauses and re-snapshots
      // once at a new generation. The subscribe snapshot is superseded by the
      // resume snapshot via `latest`, so exactly one snapshot is applied.
      // Repeating resume while already live is a no-op (no resync storm).
      const resuming = paused || needsSubscribe || !subscribed
      paused = false
      if (needsSubscribe || !subscribed) {
        sendSubscribe()
        if (selected) sendSelectFrame(selected.id)
        else if (needsDeselect) sendSelectFrame(null)
        needsSelect = needsDeselect = false
        // A resumed session has no memory of the previous conversation request;
        // replay it once unless a paused request is already pending.
        if (!flushPendingMessages()) resendMessages()
      }
      else {
        if (needsSelect) { needsSelect = false; if (selected) sendSelectFrame(selected.id) }
        else if (needsDeselect) { needsDeselect = false; sendSelectFrame(null) }
        flushPendingMessages()
      }
      if (!resuming) return
      const request_id = newRequestId(); track('snapshot', request_id); send({ type: 'resume', request_id })
    },
    close() { closed = true; clearTimers(); clearTimeout(searchBusyTimer); for (const kind of [...requestTimers.keys()]) clearRequestTimer(kind); connection++; try { socket?.close(1000) } catch { /* already closed */ } socket = undefined; opts.onState('retrying') },
  }
}

