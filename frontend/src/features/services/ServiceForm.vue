<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref, watch } from 'vue'
import type { RetryAccepted, RetryInput, ServiceInput } from '@/generated/contracts'
import { api, ApiError, errorMessage } from '@/shared/api/client'
import { guardModeOptions, guardStatusDetail, guardStatusLabel, type GuardCapability } from '@/shared/guard'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { backendPayload, guardDraft, validateGuardScope } from './guardBackend'
import {
  DECODER_OPTIONS,
  framingDefaults,
  framingDraftFor,
  framingPayload,
  isFramingDecoder,
  isTcpOnly,
  validateFraming,
  type DecoderId,
  type FramingProfileInput,
} from './decoders'
import { RELAY_NOTICE, RELAY_SUBSTITUTION_OPTIONS, relayDraft, relayPayload, validateRelay, type RelayInput } from './relay'
import { serviceErrorText, serviceRequest } from './serviceApi'

/** Wire fields narrowed to the typed shapes checked against the generated contract (see decoders.ts / relay.ts). */
type ServiceSaveInput = ServiceInput & { name?: string; framing?: FramingProfileInput; relay?: RelayInput }
const props = defineProps<{ service?: Omit<ServiceInput, 'expected_revision'> & { id: string;name?:string; framing?: FramingProfileInput; relay?: RelayInput }; revision: number;guardStatus?:GuardCapability }>()
const emit = defineEmits<{ saved: []; busy: [value: boolean] }>()
const initial = props.service
const form = reactive({
  name:initial?.name??initial?.id??'',
  transport: initial?.transport ?? 'tcp',
  protocol_id: initial?.protocol_id ?? 'raw',
  enabled: initial?.enabled ?? true,
  retain_history: initial?.retain_history ?? true,
})
const guard = reactive(guardDraft(initial?.backend))
// Capture decoder framing parameters; loaded from the saved service so editing
// round-trips, otherwise the documented defaults of the selected decoder.
const framing = reactive(
  initial?.framing && isFramingDecoder(form.protocol_id)
    ? framingDraftFor(form.protocol_id, initial.framing)
    : framingDefaults(isFramingDecoder(form.protocol_id) ? form.protocol_id : 'delimiter'),
)
// Traffic handling: capture in place (default) or relay to another host.
const relay = reactive(relayDraft(initial?.relay))
// Switching to UDP must never leave a TCP-only decoder selected.
watch(() => form.transport, transport => {
  if (transport === 'udp' && isTcpOnly(form.protocol_id as DecoderId)) form.protocol_id = 'raw'
})
// A decoder change starts from that decoder's documented defaults.
watch(() => form.protocol_id, id => {
  Object.assign(framing, framingDefaults(isFramingDecoder(id) ? id : 'delimiter'))
})
const framingError = computed(() => validateFraming(form.transport, form.protocol_id, framing))
const relayError = computed(() => validateRelay(relay))
const guardModeChoices = computed(() => guardModeOptions(props.guardStatus, initial?.backend?.kind === 'guard' ? initial.backend.inspection_mode : undefined))
const guardStatusText = computed(() => guardStatusLabel(props.guardStatus))
const guardStatusHelp = computed(() => guardStatusDetail(props.guardStatus))

const savedId=ref(initial?.id), savedRevision=ref(props.revision)
const savedEnabled=ref(initial?.enabled ?? false)
const saving = ref(false)
const error = ref('')
const showRetry = ref(false)
const retrying = ref(false)
const retryGeneration = ref(0)
let retryTimer: ReturnType<typeof setTimeout> | undefined
onBeforeUnmount(() => { retryGeneration.value++; if (retryTimer) clearTimeout(retryTimer) })
async function save() {
  if (saving.value) return
  const guardScope = validateGuardScope(guard, props.guardStatus, initial?.backend?.kind === 'guard' ? initial.backend.inspection_mode : undefined)
  error.value = !form.name.trim()||new TextEncoder().encode(form.name.trim()).length>256?'Enter a service name up to 256 UTF-8 bytes.':guardScope?.error ?? ''
  if (!error.value) error.value = framingError.value || relayError.value
  if (error.value) return
  saving.value = true
  emit('busy', true)
  try {
    const input: ServiceSaveInput = {
      name:form.name.trim(),
      transport: form.transport,
      protocol_id: form.protocol_id.trim(),
      enabled: form.enabled,
      retain_history: form.retain_history,
      backend: backendPayload(guard, guardScope?.value),
      expected_revision: savedRevision.value,
    }
    // Framing parameters are sent only for the framing decoder ids; relay only
    // when the operator chose relay instead of capture in place.
    const framingField = framingPayload(form.protocol_id, framing)
    if (framingField) input.framing = framingField
    const relayField = relayPayload(relay)
    if (relayField) input.relay = relayField
    savedEnabled.value = input.enabled
    if (savedId.value) {
      await serviceRequest(`/services/${encodeURIComponent(savedId.value)}`, 'PATCH', input)
      savedRevision.value = input.expected_revision + 1
    } else {
      const created = await serviceRequest<{id?:string}>('/services', 'POST', input)
      if (typeof created.id === 'string') { savedId.value = created.id; savedRevision.value = input.expected_revision + 1 }
    }
    showRetry.value = false
    emit('saved')
  } catch (cause) {
    error.value = serviceErrorText(cause)
    showRetry.value = Boolean(savedId.value && savedEnabled.value && error.value.startsWith('Service saved;'))
  }
  finally { saving.value = false; emit('busy', false) }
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
    <div class="space-y-2"><Label for="service-name">Name</Label><Input id="service-name" v-model="form.name" required maxlength="256" :disabled="saving" placeholder="e.g. Aquarius" /></div>
    <div class="space-y-2">
      <Label for="service-transport">Transport</Label>
      <Select v-model="form.transport" :disabled="saving">
        <SelectTrigger id="service-transport"><SelectValue /></SelectTrigger>
        <SelectContent><SelectItem value="tcp">TCP</SelectItem><SelectItem value="udp">UDP</SelectItem></SelectContent>
      </Select>
    </div>
    <div class="space-y-3 rounded-md border p-3" data-guard-scope>
      <p class="text-sm font-medium">What traffic to watch</p>
      <p class="text-xs text-muted-foreground" data-guard-status>{{ guardStatusText }}</p>
      <p class="text-xs text-muted-foreground">{{ guardStatusHelp }}</p>
      <div class="space-y-2">
        <Label for="guard-interfaces">Observation interfaces</Label>
        <Input id="guard-interfaces" v-model="guard.interfaces" :disabled="saving" placeholder="e.g. lab0, eth1" aria-describedby="guard-interfaces-help" />
        <p id="guard-interfaces-help" class="text-xs text-muted-foreground">Up to 8 existing Linux interfaces. Wildcards and whole-machine attachment are not accepted.</p>
      </div>
      <div class="space-y-2">
        <Label for="guard-addresses">Local service addresses</Label>
        <Input id="guard-addresses" v-model="guard.local_addresses" :disabled="saving" placeholder="e.g. 192.0.2.10, 2001:db8::10" aria-describedby="guard-addresses-help" />
        <p id="guard-addresses-help" class="text-xs text-muted-foreground">Concrete unicast addresses the service listens on. No 0.0.0.0 or multicast scope.</p>
      </div>
      <div class="space-y-2">
        <Label for="guard-ports">Service ports</Label>
        <Input id="guard-ports" v-model="guard.service_ports" :disabled="saving" placeholder="e.g. 8000, 8443" aria-describedby="guard-ports-help" />
        <p id="guard-ports-help" class="text-xs text-muted-foreground">Up to 32 ports from 1 to 65535. Guard owns this in-place scope instead of a listener.</p>
      </div>
      <div class="space-y-2">
        <Label for="guard-mode">Blocking strictness</Label>
        <Select v-model="guard.inspection_mode" :disabled="saving">
          <SelectTrigger id="guard-mode"><SelectValue /></SelectTrigger>
          <SelectContent><SelectItem v-for="option in guardModeChoices" :key="option.value" :value="option.value" :disabled="option.disabled">{{ option.label }}</SelectItem></SelectContent>
        </Select>
        <p v-for="option in guardModeChoices.filter(item => item.value === guard.inspection_mode)" :key="option.value" class="text-xs text-muted-foreground" data-guard-mode-detail>{{ option.reason }}</p>
      </div>
      <div class="space-y-2">
        <Label for="guard-unavailable">When Guard cannot inspect the service</Label>
        <Select v-model="guard.on_unavailable" :disabled="saving">
          <SelectTrigger id="guard-unavailable"><SelectValue /></SelectTrigger>
          <SelectContent><SelectItem value="allow">Allow · the service stays reachable</SelectItem><SelectItem value="deny">Deny · the service is refused without inspection</SelectItem></SelectContent>
        </Select>
      </div>
      <p class="text-xs text-muted-foreground">This policy is enforced by Core/Guard. The UI neither runs nor proves a kernel decision.</p>
    </div>
    <div class="space-y-2">
      <p class="text-sm font-medium">How to decode it</p>
      <Label for="service-profile">Decoder</Label>
      <Select v-model="form.protocol_id" :disabled="saving">
        <SelectTrigger id="service-profile" data-decoder-select><SelectValue /></SelectTrigger>
        <SelectContent><SelectItem v-for="option in DECODER_OPTIONS" :key="option.value" :value="option.value">{{ option.label }}</SelectItem></SelectContent>
      </Select>
      <p class="text-sm text-muted-foreground">Guard decodes with its built-in decoders. The framed decoders follow the stream of bytes on TCP only.</p>
    </div>
    <div v-if="isFramingDecoder(form.protocol_id)" class="space-y-3 rounded-md border p-3" data-framing-fields>
      <div v-if="form.protocol_id === 'delimiter'" class="space-y-2">
        <Label for="framing-delimiter">Delimiter</Label>
        <Input id="framing-delimiter" v-model="framing.delimiter_text" :disabled="saving" placeholder="e.g. \r\n" aria-describedby="framing-delimiter-help" />
        <p id="framing-delimiter-help" class="text-xs text-muted-foreground">Escape sequences work: \n, \r, \t, \0, \\ or \xHH, or a short literal text. 1–64 bytes.</p>
      </div>
      <div v-if="form.protocol_id === 'fixed_size'" class="space-y-2">
        <Label for="framing-size">Frame size (bytes)</Label>
        <Input id="framing-size" v-model="framing.frame_size" type="number" min="1" :disabled="saving" />
      </div>
      <div v-if="form.protocol_id === 'length_prefix'" class="grid gap-3 sm:grid-cols-2">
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
    <div class="space-y-3 rounded-md border p-3" data-traffic-handling>
      <p class="text-sm font-medium">How to handle it</p>
      <div class="space-y-2">
        <Label for="service-relay-mode">Traffic handling</Label>
        <Select v-model="relay.mode" :disabled="saving">
          <SelectTrigger id="service-relay-mode"><SelectValue /></SelectTrigger>
          <SelectContent><SelectItem value="capture">Capture in place</SelectItem><SelectItem value="relay">Relay to another host</SelectItem></SelectContent>
        </Select>
      </div>
      <div v-if="relay.mode === 'relay'" class="space-y-3" data-relay-fields>
        <p class="text-xs text-muted-foreground">{{ RELAY_NOTICE }}</p>
        <div class="grid gap-3 sm:grid-cols-2">
          <div class="space-y-2">
            <Label for="relay-host">Destination host</Label>
            <Input id="relay-host" v-model="relay.host" :disabled="saving" placeholder="e.g. 10.0.0.5" />
          </div>
          <div class="space-y-2">
            <Label for="relay-port">Destination port</Label>
            <Input id="relay-port" v-model="relay.port" type="number" min="1" max="65535" :disabled="saving" placeholder="1–65535" />
          </div>
        </div>
        <div class="space-y-2">
          <Label for="relay-substitute">Replace flags with fakes</Label>
          <Select v-model="relay.substitute" :disabled="saving">
            <SelectTrigger id="relay-substitute"><SelectValue /></SelectTrigger>
            <SelectContent><SelectItem v-for="option in RELAY_SUBSTITUTION_OPTIONS" :key="option.value" :value="option.value">{{ option.label }}</SelectItem></SelectContent>
          </Select>
        </div>
        <p v-if="relayError" role="alert" class="text-sm text-destructive" data-relay-error>{{ relayError }}</p>
      </div>
    </div>
    <div class="flex items-center gap-2">
      <Checkbox id="service-enabled" v-model="form.enabled" :disabled="saving" />
      <Label for="service-enabled">Enable Guard observation</Label>
    </div>
    <div class="space-y-1">
      <div class="flex items-center gap-2">
        <Checkbox id="service-retain-history" v-model="form.retain_history" :disabled="saving" />
        <Label for="service-retain-history">Retain completed stream history</Label>
      </div>
      <p class="text-sm text-muted-foreground">Keeps compressed history so finished streams remain inspectable.</p>
    </div>
    <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
    <div v-if="showRetry && savedId && savedEnabled" class="space-y-2 rounded-md border p-3">
      <p class="text-sm text-muted-foreground">If the Guard rejected the snapshot, resolve the reported failure, then retry. The retry leaves this form draft unsaved.</p>
      <Button id="service-retry-listener" type="button" variant="outline" :disabled="saving || retrying" @click="retrySnapshot">{{ retrying ? 'Retrying…' : 'Retry snapshot' }}</Button>
    </div>
    <Button id="service-save" type="submit" :disabled="saving || retrying">{{ saving ? 'Saving…' : 'Save service' }}</Button>
  </form>
</template>
