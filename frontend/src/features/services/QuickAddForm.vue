<script setup lang="ts">
/**
 * Add service (operator amendment, 2026-12-15): name, colour, interface/local
 * IP, port, transport and decoder. Everything else is chosen automatically —
 * the service is enabled, keeps a history and starts in Inline mode so blocking
 * rules are possible. Framing parameters appear only for a framing decoder.
 */
import { computed, ref, watch, reactive } from 'vue'
import type { CaptureNetwork } from '@/shared/guard'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Checkbox } from '@/components/ui/checkbox'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { defaultQuickChoice, isConcreteLocalAddress, isValidInterfaceName, quickChoices, validateQuickPort, type QuickChoice } from './quickAdd'
import { servicePalette } from './colors'
import { DECODER_OPTIONS, framingDefaults, framingPayload, isFramingDecoder, validateFraming, type DecoderId, type FramingDraft } from './decoders'
import { AUTOMATIC_COLOR, colorPayload, draftName, newServicePayload, type ServiceDraft } from './serviceDraft'

const props = defineProps<{ networks?: CaptureNetwork[]; busy?: boolean; error?: string }>()
const emit = defineEmits<{
  submit: [input: ReturnType<typeof newServicePayload>, color: string | undefined]
  cancel: []
}>()

const choices = computed(() => quickChoices(props.networks))
const manual = computed(() => choices.value.length === 0)

const choiceKey = (choice: QuickChoice) => `${choice.interface} ${choice.address}`
const selected = ref('')
// Default to the single discovered pair the moment an inventory appears;
// multiple networks always require an explicit choice.
watch(choices, list => {
  if (list.length && !list.some(choice => choiceKey(choice) === selected.value)) {
    const single = defaultQuickChoice(list)
    selected.value = single ? choiceKey(single) : ''
  }
}, { immediate: true })

const name = ref('')
const color = ref(AUTOMATIC_COLOR) // 'auto' keeps the automatic preset colour
const manualInterface = ref('')
const manualAddress = ref('')
const port = ref('')
const transport = ref<'tcp' | 'udp'>('tcp')
const decoder = ref<DecoderId>('http')
const framing = reactive(framingDefaults('delimiter'))
const attempted = ref(false)

watch(decoder, id => { Object.assign(framing, framingDefaults(isFramingDecoder(id) ? id : 'delimiter')) })
// A UDP service cannot use a TCP-only decoder.
watch(transport, value => {
  if (value === 'udp' && DECODER_OPTIONS.find(option => option.value === decoder.value)?.tcp_only) decoder.value = 'raw'
})

const currentChoice = computed<QuickChoice | undefined>(() => {
  if (!manual.value) return choices.value.find(choice => choiceKey(choice) === selected.value)
  const iface = manualInterface.value.trim()
  const address = manualAddress.value.trim()
  return iface || address ? { interface: iface, address } : undefined
})

const portNumber = computed(() => {
  const parsed = Number(port.value.trim())
  return Number.isSafeInteger(parsed) && parsed >= 1 && parsed <= 65535 ? parsed : undefined
})

const draft = computed<ServiceDraft | undefined>(() =>
  currentChoice.value && portNumber.value !== undefined
    ? { name: name.value, interface: currentChoice.value.interface, address: currentChoice.value.address, port: portNumber.value, transport: transport.value, decoder: decoder.value }
    : undefined,
)

const summary = computed(() => (draft.value ? draftName(draft.value) : ''))

const draftError = computed(() => {
  if (!attempted.value) return ''
  const choice = currentChoice.value
  if (!choice) return manual.value
    ? 'Enter the exact interface and local IP the service listens on.'
    : 'Select the interface and local IP the service listens on.'
  if (manual.value) {
    if (!isValidInterfaceName(choice.interface)) return 'Enter a valid Linux interface name.'
    if (!isConcreteLocalAddress(choice.address)) return 'Enter the local IPv4 address on this interface. (S02)'
  }
  const portError = validateQuickPort(port.value)
  if (portError) return portError
  if (new TextEncoder().encode(name.value.trim()).length > 256) return 'Enter a name up to 256 UTF-8 bytes.'
  const option = DECODER_OPTIONS.find(item => item.value === decoder.value)
  if (transport.value === 'udp' && option?.tcp_only) return `${option.label} is TCP only. Choose TCP or another decoder.`
  return isFramingDecoder(decoder.value) ? validateFraming(transport.value, decoder.value, framing) : ''
})

function submit() {
  attempted.value = true
  if (draftError.value || !draft.value) return
  const framingField = isFramingDecoder(decoder.value) ? framingPayload(decoder.value, framing) : undefined
  emit('submit', newServicePayload(draft.value, framingField as never), colorPayload(color.value) ?? undefined)
}
</script>

<template>
  <form class="grid grid-cols-2 gap-4" data-quick-add-form @submit.prevent="submit">
    <div class="space-y-2">
      <Label for="quick-name">Name <span class="font-normal text-muted-foreground">(optional)</span></Label>
      <Input id="quick-name" v-model="name" data-quick-name :disabled="busy" maxlength="256" placeholder="Leave empty to name it automatically" autocomplete="off" />
    </div>
    <div class="space-y-2">
      <Label for="quick-color">Colour</Label>
      <Select v-model="color" :disabled="busy">
        <SelectTrigger id="quick-color" class="w-full" data-quick-color><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem :value="AUTOMATIC_COLOR">Automatic</SelectItem>
          <SelectItem v-for="option in servicePalette" :key="option.value" :value="option.value">{{ option.name }}</SelectItem>
        </SelectContent>
      </Select>
    </div>
    <div class="col-span-2 space-y-2">
      <Label :for="manual ? 'quick-interface' : 'quick-network'">Interface / local IP</Label>
      <Select v-if="!manual" v-model="selected" :disabled="busy">
        <SelectTrigger id="quick-network" class="w-full" data-quick-network><SelectValue placeholder="Choose a network" /></SelectTrigger>
        <SelectContent>
          <SelectItem v-for="choice in choices" :key="choiceKey(choice)" :value="choiceKey(choice)">
            {{ choice.interface }} · {{ choice.address }}
          </SelectItem>
        </SelectContent>
      </Select>
      <div v-else class="grid gap-2 sm:grid-cols-2">
        <Input id="quick-interface" v-model="manualInterface" data-quick-manual-interface :disabled="busy" placeholder="Interface, e.g. hlab_s" autocomplete="off" />
        <Input id="quick-address" aria-label="Local IPv4 address" v-model="manualAddress" data-quick-manual-address :disabled="busy" placeholder="192.0.2.1" autocomplete="off" />
      </div>
      <p v-if="manual" class="text-xs text-muted-foreground">Guard did not report its network interfaces. Enter the exact interface and local IP the service listens on.</p>
    </div>
    <div class="space-y-2">
      <Label for="quick-port">Port</Label>
      <Input id="quick-port" v-model="port" data-quick-port inputmode="numeric" maxlength="5" :disabled="busy" placeholder="e.g. 8080" />
    </div>
    <div class="space-y-2">
      <Label for="quick-transport">Transport</Label>
      <Select v-model="transport" :disabled="busy">
        <SelectTrigger id="quick-transport" class="w-full" data-quick-transport><SelectValue /></SelectTrigger>
        <SelectContent><SelectItem value="tcp">TCP</SelectItem><SelectItem value="udp">UDP</SelectItem></SelectContent>
      </Select>
    </div>
    <div class="col-span-2 space-y-2">
      <Label for="quick-decoder">Decoder</Label>
      <Select v-model="decoder" :disabled="busy">
        <SelectTrigger id="quick-decoder" class="w-full" data-decoder-select><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem v-for="option in DECODER_OPTIONS" :key="option.value" :value="option.value" :disabled="transport === 'udp' && option.tcp_only">{{ option.label }}</SelectItem>
        </SelectContent>
      </Select>
    </div>
    <div v-if="isFramingDecoder(decoder)" class="col-span-2 space-y-3 rounded-md border p-3" data-framing-fields>
      <p class="text-sm font-medium">Framing</p>
      <div v-if="decoder === 'delimiter'" class="space-y-2">
        <Label for="framing-delimiter">Delimiter</Label>
        <Input id="framing-delimiter" v-model="framing.delimiter_text" :disabled="busy" placeholder="e.g. \r\n" />
      </div>
      <div v-if="decoder === 'fixed_size'" class="space-y-2">
        <Label for="framing-size">Frame size (bytes)</Label>
        <Input id="framing-size" v-model="framing.frame_size" type="number" min="1" :disabled="busy" />
      </div>
      <div v-if="decoder === 'length_prefix'" class="grid gap-3 sm:grid-cols-2">
        <div class="space-y-2">
          <Label for="framing-offset">Length field offset (bytes)</Label>
          <Input id="framing-offset" v-model="framing.offset" type="number" min="0" :disabled="busy" />
        </div>
        <div class="space-y-2">
          <Label for="framing-width">Length field width</Label>
          <Select v-model="framing.width" :disabled="busy">
            <SelectTrigger id="framing-width"><SelectValue /></SelectTrigger>
            <SelectContent><SelectItem value="1">1 byte</SelectItem><SelectItem value="2">2 bytes</SelectItem><SelectItem value="4">4 bytes</SelectItem><SelectItem value="8">8 bytes</SelectItem></SelectContent>
          </Select>
        </div>
        <div class="space-y-2">
          <Label for="framing-endian">Byte order</Label>
          <Select :model-value="framing.little_endian ? 'little' : 'big'" :disabled="busy" @update:model-value="value => framing.little_endian = value === 'little'">
            <SelectTrigger id="framing-endian"><SelectValue /></SelectTrigger>
            <SelectContent><SelectItem value="little">Little-endian</SelectItem><SelectItem value="big">Big-endian</SelectItem></SelectContent>
          </Select>
        </div>
        <div class="flex items-center gap-2">
          <Checkbox id="framing-includes-header" v-model="framing.includes_header" :disabled="busy" />
          <Label for="framing-includes-header">Length includes its own header</Label>
        </div>
      </div>
      <div class="space-y-2">
        <Label for="framing-max-frame">Max frame length (bytes)</Label>
        <Input id="framing-max-frame" v-model="framing.max_frame" type="number" min="1" max="8192" :disabled="busy" />
        <p class="text-xs text-muted-foreground">1 to 8192 bytes. A frame never buffers beyond this.</p>
      </div>
    </div>
    <p v-if="draftError || error" role="alert" class="col-span-2 text-sm text-destructive" data-quick-error>{{ draftError || error }}</p>
    <div class="col-span-2 flex items-center justify-end gap-2">
      <p v-if="summary && !draftError" class="mr-auto text-sm text-muted-foreground" data-quick-summary>Will appear as {{ summary }}</p>
      <Button type="button" variant="ghost" :disabled="busy" @click="emit('cancel')">Cancel</Button>
      <Button id="quick-save" type="submit" :disabled="busy">{{ busy ? 'Adding…' : 'Add service' }}</Button>
    </div>
  </form>
</template>
