<script setup lang="ts">
/**
 * Edit service (operator amendment, 2026-12-15): the same fields as Add —
 * name, colour, interface/local IP, port, transport, decoder — plus a
 * Mirroring switch and an Advanced section for the values the simple form does
 * not show. A save carries every stored field the form does not edit unchanged.
 */
import { computed, onBeforeUnmount, reactive, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import type { RetryAccepted, RetryInput, ServiceInput } from '@/generated/contracts'
import { api, ApiError, errorMessage } from '@/shared/api/client'
import { guardModeOptions, guardStatusLabel, guardStatusDetail, type GuardCapability } from '@/shared/guard'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { DECODER_OPTIONS, framingDraftFor, framingDefaults, framingPayload, isFramingDecoder, validateFraming, type DecoderId, type FramingDraft, type FramingProfileInput } from './decoders'
import { servicePalette } from './colors'
import { serviceErrorText, serviceRequest } from './serviceApi'
import { AUTOMATIC_COLOR, colorPayload, editServicePayload, hasWiderScope, scopeOf, type AdvancedDraft, type ServiceDraft, type StoredService } from './serviceDraft'
import { applyServiceMirror, loadServiceMirror, type ServiceMirrorState } from './serviceMirroring'
import { createMirroringApi, httpMirroringTransport, type MirroringApi } from '@/features/mirroring/mirroringApi'

type ServiceSaveInput = ServiceInput & { name?: string; framing?: FramingProfileInput }
const props = defineProps<{
  service: StoredService & { color?: string | null; applied_enabled?: boolean | null }
  revision: number
  guardStatus?: GuardCapability
  mirroring?: MirroringApi
}>()
const emit = defineEmits<{ saved: []; busy: [value: boolean] }>()
const router = useRouter()
const initial = props.service
const shown = scopeOf(initial)
const name = ref(initial.name ?? initial.id ?? '')
const color = ref(typeof initial.color === 'string' ? initial.color : AUTOMATIC_COLOR)
const network = reactive({ interface: shown.interface, address: shown.address, port: String(shown.port || '') })
const transport = ref<'tcp' | 'udp'>(initial.transport === 'udp' ? 'udp' : 'tcp')
const decoder = ref<DecoderId>((initial.protocol_id as DecoderId) ?? 'raw')
const guardBackend = initial.backend?.kind === 'guard' ? initial.backend : undefined
const advanced = reactive<Required<AdvancedDraft>>({
  enabled: initial.enabled ?? true,
  retain_history: initial.retain_history ?? true,
  inspection_mode: (guardBackend?.inspection_mode ?? 'inline') as Required<AdvancedDraft>['inspection_mode'],
  on_unavailable: guardBackend?.on_unavailable ?? 'allow',
})
// Capture decoder framing parameters; loaded from the saved service so editing
// round-trips, otherwise the documented defaults of the selected decoder.
const framing = reactive<FramingDraft>(
  initial.framing && isFramingDecoder(decoder.value)
    ? framingDraftFor(decoder.value, initial.framing)
    : framingDefaults(isFramingDecoder(decoder.value) ? decoder.value : 'delimiter'),
)
watch(decoder, id => { Object.assign(framing, framingDefaults(isFramingDecoder(id) ? id : 'delimiter')) })
// A UDP service cannot use a TCP-only decoder.
watch(transport, value => {
  if (value === 'udp' && DECODER_OPTIONS.find(option => option.value === decoder.value)?.tcp_only) decoder.value = 'raw'
})
const guardModeChoices = computed(() => guardModeOptions(props.guardStatus, advanced.inspection_mode))
const guardStatusText = computed(() => guardStatusLabel(props.guardStatus))
const framingError = computed(() => (isFramingDecoder(decoder.value) ? validateFraming(transport.value, decoder.value, framing) : ''))
const widerScope = hasWiderScope(initial)

// Mirroring: one policy per service, managed through the existing mirroring API.
const mirroringApi = props.mirroring ?? createMirroringApi(httpMirroringTransport)
const mirror = ref<ServiceMirrorState>({ enabled: false, shared: false, destinations: [] })
const mirrorOn = ref(false)
const mirrorDestination = ref('')
const mirrorLoading = ref(true)
const mirrorError = ref('')
void (async () => {
  try {
    mirror.value = await loadServiceMirror(mirroringApi, initial.id!)
    mirrorOn.value = mirror.value.enabled
    mirrorDestination.value = mirror.value.policyId ? (await mirroringApi.listPolicies()).policies.find(p => p.id === mirror.value.policyId)?.destination_id ?? '' : (mirror.value.destinations[0]?.id ?? '')
  } catch (cause) { mirrorError.value = `Mirroring status unavailable: ${errorMessage(cause)}` }
  finally { mirrorLoading.value = false }
})()

const savedId = ref(initial.id), savedRevision = ref(props.revision)
const savedEnabled = ref(initial.enabled ?? false)
const saving = ref(false)
const error = ref('')
const showRetry = ref(false)
const retrying = ref(false)
const retryGeneration = ref(0)
let retryTimer: ReturnType<typeof setTimeout> | undefined
onBeforeUnmount(() => { retryGeneration.value++; if (retryTimer) clearTimeout(retryTimer) })

const draft = computed<ServiceDraft>(() => ({
  name: name.value,
  interface: network.interface.trim(),
  address: network.address.trim(),
  port: Number(network.port),
  transport: transport.value,
  decoder: decoder.value,
}))

async function save() {
  if (saving.value) return
  const port = Number(network.port)
  error.value = !name.value.trim() || new TextEncoder().encode(name.value.trim()).length > 256
    ? 'Enter a service name up to 256 UTF-8 bytes.'
    : !network.interface.trim() || !network.address.trim()
      ? 'Enter the interface and the local IP the service listens on.'
      : !Number.isSafeInteger(port) || port < 1 || port > 65535
        ? 'The service port must be a whole number from 1 to 65535.'
        : framingError.value
  if (!error.value) {
    try { editServicePayload(draft.value, initial, advanced) } catch (cause) { error.value = (cause as Error).message }
  }
  if (error.value) return
  saving.value = true
  emit('busy', true)
  try {
    // `enabled` stays in the request: it is required, and the Advanced section owns it.
    const payload = editServicePayload(draft.value, initial, advanced)
    const framingField = isFramingDecoder(decoder.value) ? framingPayload(decoder.value, framing) : undefined
    const input: ServiceSaveInput = { ...payload, ...(framingField ? { framing: framingField } : {}), expected_revision: savedRevision.value }
    savedEnabled.value = input.enabled
    await serviceRequest(`/services/${encodeURIComponent(savedId.value!)}`, 'PATCH', input)
    savedRevision.value = input.expected_revision + 1
    if (color.value !== (initial.color ?? AUTOMATIC_COLOR)) {
      await api(`/services/${encodeURIComponent(savedId.value!)}/color`, 'PUT', { color: colorPayload(color.value) })
    }
    // Mirroring is applied after the service is saved; a failure here leaves
    // the service saved and is shown on its own.
    const mirrorFailure = await applyServiceMirror(mirroringApi, savedId.value!, name.value.trim(), mirrorOn.value, mirrorDestination.value, mirror.value)
    mirrorError.value = mirrorFailure ?? ''
    mirror.value = await loadServiceMirror(mirroringApi, savedId.value!)
    showRetry.value = false
    if (mirrorFailure) {
      error.value = `The service was saved, but mirroring was not changed: ${mirrorFailure}`
      saving.value = false
      emit('busy', false)
      return
    }
    emit('saved')
  } catch (cause) {
    error.value = serviceErrorText(cause)
    showRetry.value = Boolean(savedId.value && savedEnabled.value && error.value.startsWith('Service saved;'))
  } finally { saving.value = false; emit('busy', false) }
}
function wait(ms: number) {
  return new Promise<void>(resolve => { retryTimer = setTimeout(() => { retryTimer = undefined; resolve() }, ms) })
}
async function retrySnapshot() {
  if (!savedId.value || !savedEnabled.value || retrying.value || saving.value) return
  retrying.value = true
  const generation = ++retryGeneration.value
  error.value = ''
  try {
    const payload: RetryInput = { expected_revision: savedRevision.value }
    const result = await api<RetryAccepted>(`/services/${encodeURIComponent(savedId.value)}/retry`, 'POST', payload)
    if (generation !== retryGeneration.value) return
    error.value = `Retry requested for revision ${result.revision}. Pending service and filter changes apply together.`
    for (let attempt = 0; attempt < 20 && generation === retryGeneration.value; attempt++) {
      await wait(750)
      if (generation !== retryGeneration.value) return
      const current = await api<{ revision: number; applied_revision: number; apply_status: string; apply_error?: string | null }>('/services')
      if (generation !== retryGeneration.value) return
      if (current.applied_revision >= result.revision && current.apply_status === 'applied') break
      if (current.apply_error) error.value = `${current.apply_error} Resolve the Guard-side failure, then retry.`
      if (attempt === 19) error.value = `${error.value} Retry remains pending; refresh Services to check again.`
    }
  } catch (cause) {
    if (generation !== retryGeneration.value) return
    if (cause instanceof ApiError && cause.status === 409) {
      try {
        const current = await api<{ revision: number }>('/services')
        if (generation !== retryGeneration.value) return
        savedRevision.value = current.revision
        error.value = `Service configuration changed. Refreshed to revision ${current.revision}; retry again. Your draft was not saved.`
      } catch { error.value = errorMessage(cause) }
    } else error.value = errorMessage(cause)
  } finally {
    if (generation === retryGeneration.value) retrying.value = false
  }
}
</script>

<template>
  <form id="service-form" class="space-y-4" @submit.prevent="save">
    <div class="grid gap-4 sm:grid-cols-2">
      <div class="space-y-2"><Label for="service-name">Name</Label><Input id="service-name" v-model="name" required maxlength="256" :disabled="saving" placeholder="e.g. Aquarius" /></div>
      <div class="space-y-2">
        <Label for="service-color">Colour</Label>
        <Select v-model="color" :disabled="saving">
          <SelectTrigger id="service-color" class="w-full" data-service-color><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem :value="AUTOMATIC_COLOR">Automatic</SelectItem>
            <SelectItem v-for="option in servicePalette" :key="option.value" :value="option.value">{{ option.name }}</SelectItem>
          </SelectContent>
        </Select>
      </div>
    </div>
    <div class="grid gap-4 sm:grid-cols-3">
      <div class="space-y-2"><Label for="service-interface">Interface</Label><Input id="service-interface" v-model="network.interface" :disabled="saving" placeholder="e.g. eth0" /><p v-if="widerScope" class="text-xs text-muted-foreground">This service also watches further interfaces, addresses or ports. They stay unchanged unless Advanced is edited.</p></div>
      <div class="space-y-2"><Label for="service-address">Local IP</Label><Input id="service-address" v-model="network.address" :disabled="saving" placeholder="e.g. 192.0.2.10" /></div>
      <div class="space-y-2"><Label for="service-port">Port</Label><Input id="service-port" v-model="network.port" inputmode="numeric" maxlength="5" :disabled="saving" placeholder="e.g. 8080" /></div>
    </div>
    <div class="grid gap-4 sm:grid-cols-2">
      <div class="space-y-2">
        <Label for="service-transport">Transport</Label>
        <Select v-model="transport" :disabled="saving">
          <SelectTrigger id="service-transport"><SelectValue /></SelectTrigger>
          <SelectContent><SelectItem value="tcp">TCP</SelectItem><SelectItem value="udp">UDP</SelectItem></SelectContent>
        </Select>
      </div>
      <div class="space-y-2">
        <Label for="service-profile">Decoder</Label>
        <Select v-model="decoder" :disabled="saving">
          <SelectTrigger id="service-profile" data-decoder-select><SelectValue /></SelectTrigger>
          <SelectContent><SelectItem v-for="option in DECODER_OPTIONS" :key="option.value" :value="option.value" :disabled="transport === 'udp' && option.tcp_only">{{ option.label }}</SelectItem></SelectContent>
        </Select>
      </div>
    </div>
    <div v-if="isFramingDecoder(decoder)" class="space-y-3 rounded-md border p-3" data-framing-fields>
      <p class="text-sm font-medium">Framing</p>
      <div v-if="decoder === 'delimiter'" class="space-y-2">
        <Label for="framing-delimiter">Delimiter</Label>
        <Input id="framing-delimiter" v-model="framing.delimiter_text" :disabled="saving" placeholder="e.g. \r\n" aria-describedby="framing-delimiter-help" />
        <p id="framing-delimiter-help" class="text-xs text-muted-foreground">Escape sequences work: \n, \r, \t, \0, \\ or \xHH, or a short literal text. 1–64 bytes.</p>
      </div>
      <div v-if="decoder === 'fixed_size'" class="space-y-2">
        <Label for="framing-size">Frame size (bytes)</Label>
        <Input id="framing-size" v-model="framing.frame_size" type="number" min="1" :disabled="saving" />
      </div>
      <div v-if="decoder === 'length_prefix'" class="grid gap-3 sm:grid-cols-2">
        <div class="space-y-2">
          <Label for="framing-offset">Length field offset (bytes)</Label>
          <Input id="framing-offset" v-model="framing.offset" type="number" min="0" :disabled="saving" />
        </div>
        <div class="space-y-2">
          <Label for="framing-width">Length field width</Label>
          <Select v-model="framing.width" :disabled="saving">
            <SelectTrigger id="framing-width"><SelectValue /></SelectTrigger>
            <SelectContent><SelectItem value="1">1 byte</SelectItem><SelectItem value="2">2 bytes</SelectItem><SelectItem value="4">4 bytes</SelectItem><SelectItem value="8">8 bytes</SelectItem></SelectContent>
          </Select>
        </div>
        <div class="space-y-2">
          <Label for="framing-endian">Byte order</Label>
          <Select :model-value="framing.little_endian ? 'little' : 'big'" :disabled="saving" @update:model-value="value => framing.little_endian = value === 'little'">
            <SelectTrigger id="framing-endian"><SelectValue /></SelectTrigger>
            <SelectContent><SelectItem value="little">Little-endian</SelectItem><SelectItem value="big">Big-endian</SelectItem></SelectContent>
          </Select>
        </div>
        <div class="flex items-center gap-2">
          <Checkbox id="framing-includes-header" v-model="framing.includes_header" :disabled="saving" />
          <Label for="framing-includes-header">Length includes its own header</Label>
        </div>
      </div>
      <div class="space-y-2">
        <Label for="framing-max-frame">Max frame length (bytes)</Label>
        <Input id="framing-max-frame" v-model="framing.max_frame" type="number" min="1" max="8192" :disabled="saving" />
        <p class="text-xs text-muted-foreground">1 to 8192 bytes. A frame never buffers beyond this.</p>
      </div>
      <p v-if="framingError" role="alert" class="text-sm text-destructive" data-framing-error>{{ framingError }}</p>
    </div>

    <div class="space-y-3 rounded-md border p-3" data-service-mirroring>
      <div class="flex items-center justify-between gap-3">
        <div>
          <p class="text-sm font-medium">Mirroring</p>
          <p class="text-xs text-muted-foreground">Send diagnostic copies of this service's traffic to a collector. Copies never affect the service or its filters.</p>
        </div>
        <Switch id="service-mirroring" v-model="mirrorOn" :disabled="saving || mirrorLoading || mirror.shared" :aria-label="'Mirroring for ' + name" />
      </div>
      <p v-if="mirror.shared" class="text-xs text-muted-foreground" data-mirror-shared>This service shares a mirror policy with other services. Manage it on the <Button type="button" variant="link" class="h-auto p-0" @click="router.push('/mirroring')">Mirroring page</Button>.</p>
      <div v-else-if="mirrorOn" class="space-y-2">
        <Label for="mirror-destination">Destination</Label>
        <Select v-model="mirrorDestination" :disabled="saving || mirrorLoading">
          <SelectTrigger id="mirror-destination" class="w-full"><SelectValue placeholder="Choose a destination" /></SelectTrigger>
          <SelectContent><SelectItem v-for="option in mirror.destinations" :key="option.id" :value="option.id">{{ option.name }}</SelectItem></SelectContent>
        </Select>
        <p v-if="!mirrorLoading && !mirror.destinations.length" class="text-xs text-muted-foreground" data-mirror-no-destination>There is no mirror destination yet. Add one on the <Button type="button" variant="link" class="h-auto p-0" @click="router.push('/mirroring')">Mirroring page</Button>, then enable mirroring here.</p>
      </div>
      <p v-if="mirrorError && !error" role="alert" class="text-sm text-destructive" data-mirror-error>{{ mirrorError }}</p>
    </div>

    <details class="rounded-md border p-3" data-service-advanced>
      <summary class="cursor-pointer text-sm font-medium">Advanced</summary>
      <div class="mt-3 space-y-3">
        <p class="text-xs text-muted-foreground" data-guard-status>{{ guardStatusText }}</p>
        <div class="flex items-center gap-2"><Checkbox id="service-enabled" v-model="advanced.enabled" :disabled="saving" /><Label for="service-enabled">Service enabled</Label></div>
        <div class="space-y-1">
          <div class="flex items-center gap-2"><Checkbox id="service-retain-history" v-model="advanced.retain_history" :disabled="saving" /><Label for="service-retain-history">Keep a history of finished streams</Label></div>
        </div>
        <div class="grid gap-3 sm:grid-cols-2">
          <div class="space-y-2">
            <Label for="guard-mode">Blocking strictness</Label>
            <Select v-model="advanced.inspection_mode" :disabled="saving">
              <SelectTrigger id="guard-mode"><SelectValue /></SelectTrigger>
              <SelectContent><SelectItem v-for="option in guardModeChoices" :key="option.value" :value="option.value" :disabled="option.disabled">{{ option.label }}</SelectItem></SelectContent>
            </Select>
            <p v-for="option in guardModeChoices.filter(item => item.value === advanced.inspection_mode)" :key="option.value" class="text-xs text-muted-foreground" data-guard-mode-detail>{{ option.reason }}</p>
          </div>
          <div class="space-y-2">
            <Label for="guard-unavailable">When Guard cannot inspect the service</Label>
            <Select v-model="advanced.on_unavailable" :disabled="saving">
              <SelectTrigger id="guard-unavailable"><SelectValue /></SelectTrigger>
              <SelectContent><SelectItem value="allow">Allow · the service stays reachable</SelectItem><SelectItem value="deny">Deny · the service is refused without inspection</SelectItem></SelectContent>
            </Select>
          </div>
        </div>
      </div>
    </details>
    <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
    <div v-if="showRetry && savedId && savedEnabled" class="space-y-2 rounded-md border p-3">
      <p class="text-sm text-muted-foreground">If the Guard rejected the snapshot, resolve the reported failure, then retry. The retry leaves this form draft unsaved.</p>
      <Button id="service-retry-listener" type="button" variant="outline" :disabled="saving || retrying" @click="retrySnapshot">{{ retrying ? 'Retrying…' : 'Retry snapshot' }}</Button>
    </div>
    <Button id="service-save" type="submit" :disabled="saving || retrying">{{ saving ? 'Saving…' : 'Save service' }}</Button>
  </form>
</template>
