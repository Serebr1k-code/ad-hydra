import { computed, ref } from 'vue'
import type { LiveQuery, SearchItem } from './liveSocket'
import { mergeMessages } from './live'
import type { Flow, Message } from './traffic'

export function listQuery(query: string): LiveQuery {
  const params = new URLSearchParams(query)
  const number = (key: string) => {
    const raw = params.get(key)
    return raw && Number.isFinite(Number(raw)) ? Number(raw) : null
  }
  return {
    newest_first: true, limit: 100,
    client_ip: params.get('client_ip'), source_ip: params.get('source_ip'), destination_ip: params.get('destination_ip'),
    since_ms: number('since_ms'), until_ms: number('until_ms'),
    transport: number('transport'), direction: number('direction'),
    field_path: params.get('field_path'), field_value: params.get('field_value'), matched_rule: params.get('matched_rule'),
    has_flag: params.has('has_flag') ? params.get('has_flag') === 'true' : null,
    min_packet_bytes: number('min_packet_bytes'), max_packet_bytes: number('max_packet_bytes'),
  }
}

/** Freeze presentation only. The socket stays available for explicit reads and searches. */
export function useStreamPages() {
  const paused = ref(false)
  const cursors = ref<number[]>([])
  const after = computed(() => cursors.value.at(-1))
  const frozen = computed(() => paused.value || after.value !== undefined)
  function older(cursor: number) {
    cursors.value = [...cursors.value.slice(-127), cursor]
  }
  function newer() { cursors.value.pop() }
  function reset() { cursors.value = [] }
  // When live arrivals displace the oldest card, the snapshot cursor is stale.
  function liveCursor(rows: Flow[], previous: number | null) {
    const tail = rows.at(-1)
    if (rows.length < 500 || !tail || !('seq' in tail) || typeof tail.seq !== 'number') return previous
    return tail.seq
  }
  return { paused, after, frozen, older, newer, reset, liveCursor }
}

export type HistoryMove = 'older' | 'newer' | 'latest' | 'first'
export type HistoryRead = { after?: number; newest_first: boolean; limit: number }

/** Cursors are database sequence numbers, not row offsets or timestamps. */
export function useConversationHistory() {
  const messages = ref<Message[]>([])
  const focusHit = ref<SearchItem>()
  const notice = ref('')
  const older = ref(false), newer = ref(false), following = ref(true)
  let request: HistoryMove | 'hit' | 'context' = 'latest'
  let hitPage: Message[] = []
  function reset() {
    messages.value = []
    hitPage = []
    focusHit.value = undefined
    notice.value = ''
    older.value = newer.value = false
    following.value = true
    request = 'latest'
  }
  function open(hit?: SearchItem, closed = false): HistoryRead {
    reset()
    if (hit?.message_id && hit.stream_sequence && Number.isSafeInteger(hit.stream_sequence)) {
      request = 'hit'
      focusHit.value = hit
      following.value = false
      return { after: hit.stream_sequence - 1, newest_first: false, limit: 25 }
    }
    if (closed && !hit?.message_id) {
      request = 'first'
      following.value = false
      return { newest_first: false, limit: 100 }
    }
    if (hit?.message_id) notice.value = 'This result has no history position. Showing the latest messages.'
    return { newest_first: true, limit: 100 }
  }
  function move(direction: HistoryMove): HistoryRead {
    if (direction === 'latest') return open()
    const edge = direction === 'older' ? messages.value[0] : messages.value.at(-1)
    const seq = edge?.stream_sequence
    if (direction !== 'first' && typeof seq !== 'number') return open()
    following.value = false
    request = direction
    focusHit.value = undefined
    hitPage = []
    notice.value = ''
    return { after: direction === 'first' ? undefined : Number(seq), newest_first: direction === 'older', limit: 100 }
  }
  function receive(page: Message[], cursor: number | null): HistoryRead | undefined {
    if (request === 'hit') {
      if (!page.some(row => row.message_id === focusHit.value?.message_id)) {
        notice.value = 'This match is no longer available. Return to the latest messages or search again.'
        return
      }
      // Read the preceding exchanges too. Sparse sequences make arithmetic offsets unsafe.
      hitPage = page
      messages.value = page
      newer.value = cursor !== null
      request = 'context'
      return { after: focusHit.value!.stream_sequence, newest_first: true, limit: 25 }
    }
    if (request === 'context') {
      messages.value = mergeMessages(hitPage, page)
      older.value = cursor !== null
      return
    }
    const backwards = request === 'latest' || request === 'older'
    if (!page.length && (request === 'older' || request === 'newer')) {
      if (backwards) older.value = false
      else newer.value = false
      notice.value = 'No more retained messages in this direction.'
      return
    }
    older.value = backwards ? cursor !== null : request === 'newer'
    newer.value = backwards ? request === 'older' : cursor !== null
    messages.value = mergeMessages(request === 'latest' ? messages.value : [], page)
  }
  return { messages, focusHit, notice, older, newer, following, open, move, receive, reset }
}
