<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import type { ListResponse, RetryAccepted, RetryInput, ServiceInput } from '@/generated/contracts'
import { api, ApiError, errorMessage } from '@/shared/api/client'
import { listServices } from '@/shared/api/services'
import { applyErrorBanner, applyErrorCode, splitErrorReference } from '@/shared/api/errors'
import { guardStatusLabel, parseGuardCapability, RELAY_HINT, relayListenerLines, type GuardCapability } from '@/shared/guard'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import DataTable from '@/components/DataTable.vue'
import ServiceForm from './ServiceForm.vue'
import QuickAddForm from './QuickAddForm.vue'
import { serviceStatusLabel } from './quickAdd'
import { planFollowUp, timeoutWaitingMessage } from './applyFollowUp'
import { pauseResumePayload } from './serviceDraft'
import { serviceErrorText, serviceRequest } from './serviceApi'
import { backendLabel, unavailableLabel } from './backend'
import { applyStatusLabel, decoderShortLabel } from '@/shared/labels'
import type { FramingProfileInput } from './decoders'
import type { RelayInput } from './relay'
import ServiceColorDialog from './ServiceColorDialog.vue'
import { deleteWithFreshRevision } from './revisionDelete'
import { resolveServiceColors } from './colors'
import { useRoute, useRouter } from 'vue-router'
function scopeLabel(service: { transport: string; backend?: { kind?: string; interfaces?: string[]; local_addresses?: string[]; service_ports?: number[] } | null }): string {
  const backend = service.backend
  if (backend?.kind !== 'guard') return '—'
  const scope: string[] = []
  for (const item of backend.interfaces ?? []) scope.push(item)
  const address = backend.local_addresses?.[0]
  const port = backend.service_ports?.[0]
  if (address && port) scope.push(`${address}:${port}`)
  return scope.join(' · ') || '—'
}
const guardStatus=ref<GuardCapability>()
const guardStatusText=computed(()=>guardStatus.value?guardStatusLabel(guardStatus.value):'')
// INLINE packet counters as last reported by Guard; absent on older builds or
// when Guard has not reported, never fabricated zeros.
const guardCountersLine=computed(()=>{
  const counters=guardStatus.value?.inline_counters
  const kernel=guardStatus.value?.kernel_literal_drops
  if (!counters && !kernel) return ''
  const summary=[`eBPF drops: ${kernel ?? 'unavailable'}`]
  if (counters) summary.push(`Queue drops: ${counters.dropped}`, `Allowed: ${counters.accepts}`,
    `Checker failures: ${counters.checker_fail_allow} allowed, ${counters.checker_fail_deny} dropped`,
    `Queue overflows: ${counters.queue_overflow}`)
  return summary.join(' · ')
})
// Relay listener state as reported by Guard; names come from the loaded services.
const relayLines=computed(()=>relayListenerLines(guardStatus.value?.relay,id=>data.value?.items.find(item=>item.id===id)?.name||undefined))
async function loadGuardStatus(){
  try {
    // Distinguish "not published" (older Core) from a live report: both leave the form on OBSERVE
    // only, and neither fabricates a capture/enforcement capability.
    guardStatus.value=parseGuardCapability(await api('/system/guard'))
  } catch {
    guardStatus.value=undefined
  }
}

type Service = Omit<ServiceInput, 'expected_revision'> & { id: string; name?:string; applied_enabled: boolean | null; color?: string | null; framing?: FramingProfileInput; relay?: RelayInput }
type Services = Omit<ListResponse, 'items'> & { items: Service[] }
const data = ref<Services | null>(null)
const busy = ref(false)
const error = ref('')
const notice = ref('')
const retrying = ref<Record<string, boolean>>({})
const retryTimers = new Map<string, ReturnType<typeof setTimeout>>()
let disposed = false
let retryGeneration = 0
const formOpen = ref(false)
const formBusy = ref(false)
const editing = ref<Service>()
const coloring = ref<Service>()
const colors = computed(() => resolveServiceColors(data.value?.items ?? []))
const formRevision = ref(0)
const formGeneration = ref(0)
const columns = [{key:'name',label:'Name'},{ key: 'color', label: 'Color' }, { key: 'transport', label: 'Transport' }, { key: 'scope', label: 'Guard scope' }, { key: 'protocol_id', label: 'Decoder' }, { key: 'actions', label: '', aria: 'Row actions' }]
let listRequest = 0
async function load(generation = retryGeneration, silent = false) {
  if (disposed || generation !== retryGeneration) return
  const request = ++listRequest
  clearTimeout(pendingRefreshTimer)
  pendingRefreshTimer = undefined
  if (!silent) busy.value = true
  error.value = ''
  try {
    const services = await listServices<Service>(api)
    if (disposed || generation !== retryGeneration || request !== listRequest) return
    if (services.revision !== data.value?.revision) followUntil = undefined
    data.value = services
    schedulePendingRefresh(generation, services)
  } catch (cause) {
    if (disposed || generation !== retryGeneration || request !== listRequest) return
    timeoutWaiting.value = false
    error.value = errorMessage(cause)
  } finally { if (!disposed && generation === retryGeneration && request === listRequest && !silent) busy.value = false }
}

// Core can still acknowledge a change after the initial Guard call times out.
// Follow that revision with reads only. Manual retry owns its own timer.
let pendingRefreshTimer: ReturnType<typeof setTimeout> | undefined
let followUntil: number | undefined
let following = false
const timeoutWaiting = ref(false)
const timeoutWaitingText = timeoutWaitingMessage()
function schedulePendingRefresh(generation: number, services: Services) {
  const plan = planFollowUp(services, followUntil, Date.now())
  if (following && plan.action === 'stop') void loadGuardStatus()
  following = plan.action === 'continue'
  followUntil = plan.followUntil
  const manualRetry = Object.values(retrying.value).some(Boolean)
  timeoutWaiting.value = followUntil !== undefined && !manualRetry
  if (plan.action === 'continue' && !manualRetry) {
    pendingRefreshTimer = setTimeout(() => load(generation, true), plan.waitMs)
  }
}
function stopRetry(id: string) {
  const timer = retryTimers.get(id)
  if (timer) clearTimeout(timer)
  retryTimers.delete(id)
  const next = { ...retrying.value }
  delete next[id]
  retrying.value = next
}
function pollRetry(id: string, revision: number, deadline: number) {
  const generation = retryGeneration
  const timer = setTimeout(async () => {
    retryTimers.delete(id)
    if (disposed || generation !== retryGeneration) return
    if (Date.now() >= deadline) {
      stopRetry(id)
      notice.value = 'The Guard has not applied the pending changes yet. Resolve the reported failure, then retry again.'
      return
    }
    await load(generation)
    if (disposed || generation !== retryGeneration) return
    if (data.value && data.value.applied_revision >= revision && data.value.apply_status === 'applied') {
      stopRetry(id)
      notice.value = `Pending service and filter changes were applied at revision ${data.value.applied_revision}.`
      return
    }
    pollRetry(id, revision, deadline)
  }, 1000)
  retryTimers.set(id, timer)
}
async function retryService(service: Service) {
  if (!data.value || busy.value || Object.values(retrying.value).some(Boolean)) return
  const revision = data.value.revision
  const generation = ++retryGeneration
  clearTimeout(pendingRefreshTimer)
  followUntil = undefined
  timeoutWaiting.value = false
  retrying.value = { ...retrying.value, [service.id]: true }
  error.value = ''; notice.value = ''
  try {
    const payload: RetryInput = { expected_revision: revision }
    const result = await api<RetryAccepted>(`/services/${encodeURIComponent(service.id)}/retry`, 'POST', payload)
    if (disposed || generation !== retryGeneration) return
    notice.value = `Retry requested for revision ${result.revision}. Pending service and filter changes apply together.`
    pollRetry(service.id, result.revision, Date.now() + 20_000)
  } catch (cause) {
    if (disposed || generation !== retryGeneration) return
    stopRetry(service.id)
    if (cause instanceof ApiError && cause.status === 409) {
      await load()
      if (disposed || generation !== retryGeneration) return
      error.value = 'Service configuration changed. The list was refreshed; retry again against the current revision.'
    } else error.value = errorMessage(cause)
  }
}
function edit(service?: Service) {
  if (!data.value) return
  editing.value = service
  quickCreated.value = undefined
  quickError.value = ''
  if (service) {
    formRevision.value = data.value.revision
    formGeneration.value++
  }
  formOpen.value = true
}
function viewTraffic(id: string) {
  void router.push({ path: '/traffic', query: { service: id } })
}
function addFilter(id: string) {
  void router.push({ path: '/filters', query: { service: id, create: '1' } })
}
function serviceStatus(row: Service) {
  if (timeoutWaiting.value && row.enabled && row.applied_enabled === null) {
    return { text: 'Checking startup…', tone: 'starting' as const }
  }
  return serviceStatusLabel(row, data.value?.apply_error)
}
// Desktop quick add: the compact dialog builds the whole service input; only
// the list revision is attached here before POSTing.
const quickBusy = ref(false)
const quickError = ref('')
const quickCreated = ref<{ id: string; summary: string }>()
const createdStatus = computed(() => {
  const base = { text: 'Starting…', tone: 'starting' as const }
  if (!quickCreated.value) return base
  const service = data.value?.items.find(item => item.id === quickCreated.value!.id)
  if (!service) return base
  return serviceStatus(service)
})
const statusToneClass: Record<string, string> = {
  ready: 'text-green-400',
  starting: 'text-amber-400',
  off: 'text-muted-foreground',
  error: 'text-destructive',
}
async function quickSubmit(input: Omit<ServiceInput, 'expected_revision'> & { name: string }, color?: string) {
  if (!data.value || quickBusy.value) return
  quickBusy.value = true
  quickError.value = ''
  try {
    const created = await serviceRequest<{ id?: string }>('/services', 'POST', { ...input, expected_revision: data.value.revision })
    quickCreated.value = {
      id: typeof created.id === 'string' ? created.id : '',
      summary: input.name,
    }
    // A chosen colour is a separate, cosmetic save. If it fails, the service
    // still exists; the operator sees the error and can set the colour later.
    if (color && quickCreated.value.id) {
      try { await api(`/services/${encodeURIComponent(quickCreated.value.id)}/color`, 'PUT', { color } satisfies import('@/generated/contracts').ServiceColorInput) }
      catch (cause) { quickError.value = `The service was added, but its colour was not saved: ${errorMessage(cause)}` }
    }
    await load()
  } catch (cause) {
    if (cause instanceof ApiError && cause.status === 409) await load()
    quickError.value = serviceErrorText(cause)
  } finally { quickBusy.value = false }
}
async function saved() {
  formOpen.value = false
  await load()
}
async function remove(service: Service) {
  if (!window.confirm('Delete this service?')) return
  busy.value = true
  error.value = ''
  try {
    // Delete against a fresh list revision; a pending or failed apply used to
    // surface as a misleading "unknown service" instead of a revision conflict.
    await deleteWithFreshRevision({
      id: service.id,
      list: () => api<ListResponse>('/services'),
      remove: (id, revision) => api(`/services/${encodeURIComponent(id)}?expected_revision=${revision}`, 'DELETE'),
    })
    await load()
  } catch (cause) { error.value = errorMessage(cause) }
  finally { busy.value = false }
}
// Pause/Resume lives on the row so the edit form does not need an enabled box.
async function toggleEnabled(service: Service) {
  if (!data.value || busy.value) return
  busy.value = true
  error.value = ''
  try {
    await serviceRequest(`/services/${encodeURIComponent(service.id)}`, 'PATCH', {
      ...pauseResumePayload(service, !service.enabled),
      expected_revision: data.value.revision,
    })
    await load()
  } catch (cause) {
    if (cause instanceof ApiError && cause.status === 409) {
      await load()
      error.value = 'Service configuration changed. The list was refreshed; try again.'
    } else error.value = serviceErrorText(cause, service.enabled ? 'pause the service' : 'resume the service')
  } finally { busy.value = false }
}
const applyBanner=computed(()=>!timeoutWaiting.value && data.value?.apply_error?applyErrorBanner(data.value.apply_error,data.value.revision):'')
const applyErrorDetails=computed(()=>data.value?.apply_error?applyErrorCode(data.value.apply_error):undefined)
const errorLine=computed(()=>splitErrorReference(error.value))
const route = useRoute(), router = useRouter()
// The traffic view links here when a TLS stream needs a certificate; the
// console links here with ?create=1 to open the compact Add service dialog.
onMounted(async () => {
  await Promise.all([load(), loadGuardStatus()])
  const wantsCreate = route.query.create === '1'
  if (wantsCreate && !disposed) {
    void router.replace({ path: '/services' })
    edit()
  }
  const target = typeof route.query.tls === 'string' ? route.query.tls : ''
  if (!target || disposed) return
  void router.replace({ path: '/services' })
  const service = data.value?.items.find(item => item.id === target)
  if (service) edit(service)
})
onBeforeUnmount(() => {
  disposed = true
  retryGeneration++
  clearTimeout(pendingRefreshTimer)
  for (const timer of retryTimers.values()) clearTimeout(timer)
  retryTimers.clear()
})
</script>

<template>
  <section class="space-y-4">
    <ServiceColorDialog :service="coloring" :color="coloring ? colors[coloring.id] ?? '#4dabf7' : '#4dabf7'" @close="coloring=undefined" @saved="load" />
    <h1 class="text-2xl font-semibold">Services</h1>
    <p class="text-sm text-muted-foreground">Add a service once to see it in Traffic and Filters. Wait for Ready before sending a test request.</p>
    <div class="flex flex-wrap items-center gap-3">
      <p v-if="data" class="text-sm text-muted-foreground">Configuration saved as change {{ data.revision }} · {{ timeoutWaiting ? 'Waiting for Guard' : applyStatusLabel(data.apply_status) }}<template v-if="data.applied_revision"> · Guard is running change {{ data.applied_revision }}</template></p>
      <Button :disabled="busy || !data" @click="edit()">Add service</Button>
      <Button variant="outline" :disabled="busy" @click="load()">Refresh</Button>
    </div>
    <div v-if="applyBanner" role="alert" class="text-sm text-destructive" data-apply-error-banner>{{ applyBanner }}<details v-if="applyErrorDetails" class="mt-1 text-xs text-muted-foreground"><summary class="cursor-pointer">Details</summary><code>{{ applyErrorDetails }}</code></details></div>
    <p v-else-if="errorLine.sentence" role="alert" class="text-sm text-destructive">{{ errorLine.sentence }}<details v-if="errorLine.reference" class="mt-1 text-xs text-muted-foreground"><summary class="cursor-pointer">Details</summary><code>Reference: {{ errorLine.reference }}</code></details></p>
    <p v-if="data?.apply_error && !timeoutWaiting" class="space-y-1 text-sm text-muted-foreground">
      <span class="block">If the Guard rejected the snapshot, resolve the reported failure, then retry.</span>
      <span class="block">Pending service and filter changes are applied together.</span>
    </p>
    <p v-if="notice" role="status" class="text-sm text-muted-foreground">{{ notice }}</p>
    <p v-if="timeoutWaiting" role="status" class="text-sm text-muted-foreground" data-apply-timeout-waiting>{{ timeoutWaitingText }}</p>
    <p v-if="guardStatusText" class="text-sm text-muted-foreground" data-services-guard-status>{{ guardStatusText }}</p>
    <p v-if="guardCountersLine" class="text-sm text-muted-foreground" data-services-guard-counters>{{ guardCountersLine }}</p>
    <p v-if="relayLines.length" class="text-sm text-muted-foreground" data-services-guard-relay>
      <span v-for="line in relayLines" :key="line" class="block">{{ line }}</span>
      <span class="block">{{ RELAY_HINT }}</span>
    </p>
    <p v-if="busy" role="status">Loading services…</p>
    <p v-else-if="data && !data.items.length" class="text-muted-foreground">No services yet. Use “Add service” to start watching traffic on one.</p>
    <DataTable v-if="data?.items.length" :columns="columns" :rows="data.items">
      <template #cell-name="{row}"><span class="font-medium">{{row.name||row.id}}</span><span class="mt-1 block text-xs" :class="statusToneClass[serviceStatus(row).tone]" :data-service-status="row.id">{{serviceStatus(row).text}}</span></template>
      <template #cell-color="{row}"><Button variant="ghost" size="sm" class="size-8 p-2" :aria-label="'Set color for ' + (row.name||row.id)" @click="coloring=row"><span class="size-4 shrink-0 rounded-sm border border-white/10" :style="{backgroundColor:colors[row.id]}" aria-hidden="true"></span></Button></template>
      <template #cell-transport="{row}"><span class="uppercase">{{row.transport}}</span></template>
      <template #cell-scope="{row}"><span class="whitespace-nowrap font-mono text-xs">{{scopeLabel(row)}}</span><span class="block text-xs text-muted-foreground">{{backendLabel(row)}}</span><span v-if="unavailableLabel(row)" class="block text-xs text-muted-foreground">{{unavailableLabel(row)}}</span></template>
      <template #cell-protocol_id="{row}">{{decoderShortLabel(row.protocol_id)}}</template>
      <template #cell-actions="{ row }"><div class="flex flex-wrap gap-2"><Button v-if="data?.apply_error && row.enabled && row.applied_enabled === null" variant="outline" size="sm" :disabled="busy || Object.values(retrying).some(Boolean)" :aria-label="`Retry snapshot for ${row.name || row.id}`" @click="retryService(row)">{{ retrying[row.id] ? 'Retrying…' : 'Retry snapshot' }}</Button><Button variant="outline" size="sm" :disabled="busy || Object.values(retrying).some(Boolean)" :aria-label="`View traffic for ${row.name || row.id}`" @click="viewTraffic(row.id)">View traffic</Button><Button variant="outline" size="sm" :disabled="busy || Object.values(retrying).some(Boolean)" :aria-label="`Add filter for ${row.name || row.id}`" @click="addFilter(row.id)">Add filter</Button><Button variant="outline" size="sm" :disabled="busy || Object.values(retrying).some(Boolean)" :aria-label="`${row.enabled ? 'Pause' : 'Resume'} ${row.name || row.id}`" @click="toggleEnabled(row)">{{ row.enabled ? 'Pause' : 'Resume' }}</Button><Button variant="outline" size="sm" :disabled="busy || Object.values(retrying).some(Boolean)" @click="edit(row)">Edit</Button><Button variant="destructive" size="sm" :disabled="busy || Object.values(retrying).some(Boolean)" @click="remove(row)">Delete</Button></div></template>

    </DataTable>
    <Dialog :open="formOpen" @update:open="value => { if (!formBusy && !quickBusy) formOpen = value }">
      <DialogContent class="max-h-[90vh] overflow-y-auto" :class="!editing && !quickCreated ? 'max-w-3xl' : ''">
        <template v-if="editing">
          <DialogHeader>
            <DialogTitle>Edit service</DialogTitle>
            <DialogDescription>Edit the traffic to watch, how to decode it, and where to mirror it.</DialogDescription>
          </DialogHeader>
          <ServiceForm v-if="formOpen" :key="formGeneration" :service="editing" :revision="formRevision" :guard-status="guardStatus" @busy="value => formBusy = value" @saved="saved" />
        </template>
        <template v-else-if="quickCreated">
          <DialogHeader>
            <DialogTitle data-quick-created-title>Service added</DialogTitle>
            <DialogDescription>{{ createdStatus.tone==='ready' ? 'New requests will appear in Traffic.' : 'Capture starts when the service is ready.' }}</DialogDescription>
          </DialogHeader>
          <div class="space-y-4" data-quick-created>
            <div class="space-y-1 rounded-md border p-3">
              <p class="text-sm font-medium">{{ quickCreated.summary }}</p>
              <p role="status" class="text-sm" :class="statusToneClass[createdStatus.tone]" data-quick-created-status>{{ createdStatus.tone==='error' ? applyBanner : error || createdStatus.text }}</p>
              <p v-if="timeoutWaiting" class="text-sm text-muted-foreground">{{ timeoutWaitingText }}</p>
            </div>
            <div class="flex flex-wrap gap-2">
              <Button variant="outline" :disabled="!quickCreated.id" data-quick-view-traffic @click="viewTraffic(quickCreated.id)">View traffic</Button>
              <Button variant="outline" :disabled="!quickCreated.id" data-quick-add-filter @click="addFilter(quickCreated.id)">Add filter</Button>
              <Button @click="formOpen = false">Done</Button>
            </div>
          </div>
        </template>
        <template v-else>
          <DialogHeader>
            <DialogTitle>Add service</DialogTitle>
            <DialogDescription>Watch traffic, keep a history and allow blocking rules. Nothing is blocked until you add a rule.</DialogDescription>
          </DialogHeader>
          <QuickAddForm :networks="guardStatus?.connected ? guardStatus.capture_networks : undefined" :busy="quickBusy" :error="quickError" @submit="quickSubmit" @cancel="formOpen = false" />
        </template>
      </DialogContent>
    </Dialog>
  </section>
</template>
