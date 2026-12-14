<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { segments } from './highlight'
import type { SearchItem, SearchPage, SearchQuery, SearchScope } from './liveSocket'
import { direction, timestamp } from './traffic'

const props = defineProps<{
  result?: SearchPage
  loading: boolean
  error?: string
  flowId?: string
  serviceId?: string
  selected?: SearchItem
  canBack: boolean
  services: { id: string; name: string }[]
}>()
const emit = defineEmits<{
  search: [query: SearchQuery]
  back: []
  retry: []
  close: []
  all: []
  more: []
  select: [item: SearchItem]
  clear: []
}>()

const q = ref('')
const scope = ref<SearchScope>('both')
const mode = ref<'text' | 'regex' | 'hex'>('text')
const service = ref(props.serviceId ?? 'all')
watch(() => props.serviceId, id => { service.value = id ?? 'all' })
let timer: ReturnType<typeof setTimeout> | undefined

const results = ref<HTMLElement>()
const tooShort = computed(() => q.value.trim().length > 0 && q.value.trim().length < minChars.value)
const items = computed(() => props.result?.items ?? [])
const coverage = computed(() => props.result?.coverage)
const partial = computed(() => Boolean(props.result?.next_cursor))
const modeHint = computed(() => {
  switch (mode.value) {
    case 'regex': return 'Rust regex (bounded, no backreferences or lookaround); matching is case-sensitive. An invalid pattern is rejected.'
    case 'hex': return 'Hex byte pairs with optional single spaces (e.g. 00 ff 1a). Matches the original retained bytes of a message; never joins across TCP gaps, directions or datagrams.'
    default: return 'Case-insensitive text in retained records. Matches within a single record.'
  }
})
const placeholder = computed(() => {
  switch (mode.value) {
    case 'hex': return 'Hex pairs, e.g. 00 ff 1a…'
    case 'regex': return 'Regular expression, at least 1 character…'
    default: return 'Literal text, at least 2 characters…'
  }
})
const minChars = computed(() => (mode.value === 'regex' ? 1 : 2))
const serviceName = (id: string) => props.services.find(item => item.id === id)?.name ?? id
function snippetSegments(item: SearchItem) {
  return segments(item.snippet, [...(item.spans ?? []), ...(item.flag_spans ?? [])])
}

function submit(): void {
  clearTimeout(timer)
  const value = q.value.trim()
  if (value.length < minChars.value) { emit('clear'); return }
  if (value.length > 256) return
  emit('search', props.flowId
    ? { q: value, mode: mode.value, scope: 'messages', flow_id: props.flowId }
    : { q: value, mode: mode.value, scope: mode.value === 'hex' ? 'messages' : scope.value, service_id: service.value === 'all' ? null : service.value })
}

function schedule(): void {
  emit('clear')
  clearTimeout(timer)
  timer = setTimeout(submit, 250)
}

watch([q, scope, service, mode, () => props.flowId], schedule)
watch(() => props.result, page => { if (!page && results.value) results.value.scrollTop = 0 })
onUnmounted(() => clearTimeout(timer))
</script>

<template>
  <section class="flex min-h-0 w-full flex-col overflow-y-auto max-md:h-96 max-md:shrink-0" aria-label="Search retained traffic">
    <div class="flex flex-wrap items-center gap-2 border-b p-3">
      <div class="flex w-full items-center justify-between gap-1">
        <label for="traffic-global-search" class="text-sm font-medium">{{ flowId ? 'Find in this stream' : 'Search all traffic' }}</label>
        <Button size="sm" variant="ghost" @click="emit('close')">Streams</Button>
      </div>
      <Input id="traffic-global-search" v-model="q" :maxlength="256" :placeholder="placeholder" autocomplete="off" @keydown.enter="submit" />
      <Select v-model="mode">
        <SelectTrigger aria-label="Search mode" class="w-28"><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem value="text">Text</SelectItem>
          <SelectItem value="regex">Regex</SelectItem>
          <SelectItem value="hex">Hex</SelectItem>
        </SelectContent>
      </Select>
      <Select v-if="!flowId && mode !== 'hex'" v-model="scope">
        <SelectTrigger aria-label="Search scope" class="w-36"><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem value="both">Messages + flows</SelectItem>
          <SelectItem value="messages">Messages</SelectItem>
          <SelectItem value="flows">Flows</SelectItem>
        </SelectContent>
      </Select>
      <Select v-if="!flowId" v-model="service">
        <SelectTrigger aria-label="Search service" class="max-w-full flex-1"><SelectValue placeholder="All services" /></SelectTrigger>
        <SelectContent>
          <SelectItem value="all">All services</SelectItem>
          <SelectItem v-for="item in services" :key="item.id" :value="item.id">{{ item.name }}</SelectItem>
        </SelectContent>
      </Select>
      <Button v-else variant="outline" size="sm" @click="emit('all')">All streams</Button>
    <p v-if="tooShort" class="text-xs text-muted-foreground">Enter at least {{ minChars }} characters.</p>
    <p v-else-if="!result" class="text-xs text-muted-foreground">{{ modeHint }}</p>
    <p v-if="error" role="alert" class="text-xs text-destructive">{{ error }}</p>
    <p v-if="error && q.length >= minChars"><Button size="sm" variant="outline" data-search-retry @click="emit('retry')">Retry search</Button></p>
    <p v-if="loading" role="status" class="text-xs text-muted-foreground">Searching retained traffic…</p>
    <div v-if="result" class="flex flex-wrap gap-x-2 text-xs text-muted-foreground" role="status">
      <span>{{ items.length }} matches on this page</span>
      <span>{{ coverage?.scanned ?? 0 }} rows scanned</span>
      <span v-if="partial" class="text-amber-400">More history available</span>
      <span v-if="coverage?.undecodable">· {{ coverage.undecodable }} undecodable rows skipped</span>
      <span v-if="coverage?.byte_unavailable">· {{ coverage.byte_unavailable }} rows without retained original bytes (not byte-searched)</span>
    </div>
    </div>
    <div ref="results" class="min-h-24 flex-1 overflow-y-auto">
    <ul v-if="items.length" class="divide-y" aria-label="Search results">
      <li v-for="item in items" :key="item.kind + ':' + (item.message_id ?? item.flow_id)">
        <Button variant="ghost" class="block h-auto w-full whitespace-normal rounded-none px-3 py-2 text-left font-normal aria-pressed:bg-accent" :aria-pressed="selected?.flow_id === item.flow_id && selected?.message_id === item.message_id" @click="emit('select',item)">
        <span class="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
          <span class="truncate font-medium text-foreground">{{ serviceName(item.service_id) }}</span>
          <span>{{ timestamp(item.occurred_ms).replace('T',' ').slice(0,19) }}</span>
          <span v-if="item.direction">{{ direction(item.direction) }}</span>
          <span v-else>Stream details</span>
          <Badge v-if="item.has_flag" class="border-amber-500/60 bg-amber-500/10 text-amber-500">Flag</Badge>
        </span>
        <span class="mt-1 block whitespace-pre-wrap font-mono text-xs [overflow-wrap:anywhere]"><template v-for="(part, index) in snippetSegments(item)" :key="index"><mark v-if="part.flag" class="rounded-sm bg-amber-500/25 text-amber-200">{{ part.text }}</mark><template v-else>{{ part.text }}</template></template></span>
        </Button>
      </li>
    </ul>
    <p v-else-if="result && !loading" class="p-3 text-sm text-muted-foreground">No matches in the records checked on this page.</p>
    </div>
    <div v-if="canBack || partial" class="flex flex-wrap justify-between gap-1 border-t p-2">
      <Button v-if="canBack" variant="outline" size="sm" :disabled="loading" @click="emit('back')">Previous</Button>
      <Button v-if="partial" variant="outline" size="sm" :disabled="loading" @click="emit('more')">{{ items.length ? 'More results' : 'Continue search' }}</Button>
    </div>
  </section>
</template>
