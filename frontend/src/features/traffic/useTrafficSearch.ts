import { computed, ref } from 'vue'
import type { SearchPage, SearchQuery } from './liveSocket'

/** One result window, plus cursor bookmarks. Never drop hits as the cursor advances. */
export function useTrafficSearch() {
  const result = ref<SearchPage>()
  const loading = ref(false)
  const error = ref('')
  const previous = ref<(string | null)[]>([])
  const canBack = computed(() => previous.value.length > 0)
  let query: SearchQuery | undefined
  let current: string | null = null
  let continuations = 0

  function clear() {
    query = undefined
    result.value = undefined
    loading.value = false
    error.value = ''
    previous.value = []
  }
  function read(after: string | null) {
    if (!query) return
    current = after
    result.value = undefined
    error.value = ''
    continuations = 0
    loading.value = true
    return { ...query, after }
  }
  function start(value: SearchQuery) {
    clear()
    query = { ...value, limit: 50 }
    return read(null)
  }
  function next() {
    const cursor = result.value?.next_cursor
    if (!cursor || loading.value) return
    previous.value = [...previous.value.slice(-127), current]
    return read(cursor)
  }
  function back() {
    if (!canBack.value || loading.value) return
    return read(previous.value.pop() ?? null)
  }
  function fail(message: string) {
    loading.value = false
    error.value = message
  }
  function receive(page: SearchPage): SearchQuery | undefined {
    if (!query || !loading.value) return
    const prior = result.value
    const seen = new Map((prior?.items ?? []).map(item => [item.kind + ':' + (item.message_id ?? item.flow_id), item]))
    for (const item of page.items) seen.set(item.kind + ':' + (item.message_id ?? item.flow_id), item)
    const coverage = { ...page.coverage }
    for (const key of ['scanned', 'undecodable', 'byte_unavailable'] as const) {
      coverage[key] = (coverage[key] ?? 0) + (prior?.coverage[key] ?? 0)
    }
    result.value = { ...page, items: [...seen.values()], coverage }
    if (coverage.continuation && page.next_cursor && seen.size < 50 && continuations < 3) {
      continuations++
      return { ...query, after: page.next_cursor }
    }
    loading.value = false
  }
  const literal = () => query?.mode === 'text' ? query.q : undefined
  return { result, loading, error, canBack, clear, start, next, back, receive, fail, literal, retry: () => read(current) }
}
