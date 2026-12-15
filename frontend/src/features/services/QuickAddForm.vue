<script setup lang="ts">
/**
 * Compact desktop Add service dialog (December 2026 operator walkthrough):
 * one network choice, one port, one traffic type. The name is generated,
 * observe mode and history are implied, nothing is blocked. The full advanced
 * form stays on Edit; this dialog only creates.
 */
import { computed, ref, watch } from 'vue'
import type { CaptureNetwork } from '@/shared/guard'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import {
  QUICK_SERVICE_TYPES,
  defaultQuickChoice,
  quickChoices,
  quickServicePayload,
  quickSummary,
  validateQuickDraft,
  type QuickChoice,
  type QuickServiceType,
} from './quickAdd'

const props = defineProps<{ networks?: CaptureNetwork[]; busy?: boolean; error?: string }>()
const emit = defineEmits<{
  submit: [input: ReturnType<typeof quickServicePayload>]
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

const manualInterface = ref('')
const manualAddress = ref('')
const port = ref('')
const type = ref<QuickServiceType>('http')
const attempted = ref(false)

const currentChoice = computed<QuickChoice | undefined>(() => {
  if (!manual.value) return choices.value.find(choice => choiceKey(choice) === selected.value)
  const name = manualInterface.value.trim()
  const address = manualAddress.value.trim()
  return name || address ? { interface: name, address } : undefined
})

const portNumber = computed(() => {
  const parsed = Number(port.value.trim())
  return Number.isSafeInteger(parsed) && parsed >= 1 && parsed <= 65535 ? parsed : undefined
})

const draftError = computed(() => {
  if (!attempted.value) return ''
  if (!manual.value) return validateQuickDraft(currentChoice.value, port.value).error
  const name = manualInterface.value.trim()
  const address = manualAddress.value.trim()
  if (!name && !address) return 'Enter the exact interface and local IP the service listens on.'
  return validateQuickDraft(undefined, port.value, { interface: name, address }).error
})

const summary = computed(() =>
  currentChoice.value && portNumber.value !== undefined
    ? quickSummary(type.value, currentChoice.value.address, portNumber.value)
    : '',
)

function submit() {
  attempted.value = true
  if (draftError.value || !currentChoice.value || portNumber.value === undefined) return
  emit('submit', quickServicePayload(currentChoice.value, portNumber.value, type.value))
}
</script>

<template>
  <form class="grid grid-cols-[2fr_1fr_1.4fr] gap-4" data-quick-add-form @submit.prevent="submit">
    <div class="space-y-2">
      <Label :for="manual ? 'quick-interface' : 'quick-network'">Interface / local IP</Label>
      <Select v-if="!manual" v-model="selected" :disabled="busy">
        <SelectTrigger id="quick-network" class="w-full" data-quick-network><SelectValue placeholder="Choose a network" /></SelectTrigger>
        <SelectContent>
          <SelectItem v-for="choice in choices" :key="choiceKey(choice)" :value="choiceKey(choice)">
            {{ choice.interface }} · {{ choice.address }}
          </SelectItem>
        </SelectContent>
      </Select>
      <template v-else>
        <div class="grid gap-2 sm:grid-cols-2">
          <Input id="quick-interface" v-model="manualInterface" data-quick-manual-interface :disabled="busy" placeholder="Interface, e.g. hlab_s" autocomplete="off" />
          <Input id="quick-address" aria-label="Local IPv4 address" v-model="manualAddress" data-quick-manual-address :disabled="busy" placeholder="192.0.2.1" autocomplete="off" />
        </div>
        <p class="text-xs text-muted-foreground">Guard did not report its network interfaces. Enter the exact interface and local IP the service listens on.</p>
      </template>
    </div>
    <div class="contents">
      <div class="space-y-2">
        <Label for="quick-port">Port</Label>
        <Input id="quick-port" v-model="port" data-quick-port inputmode="numeric" maxlength="5" :disabled="busy" placeholder="e.g. 8080" />
      </div>
      <div class="space-y-2">
        <Label for="quick-type">Traffic type</Label>
        <Select v-model="type" :disabled="busy">
          <SelectTrigger id="quick-type" class="w-full" data-quick-type><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem v-for="option in QUICK_SERVICE_TYPES" :key="option.value" :value="option.value">{{ option.label }}</SelectItem>
          </SelectContent>
        </Select>
      </div>
    </div>
    <p v-if="draftError || error" role="alert" class="col-span-3 text-sm text-destructive" data-quick-error>{{ draftError || error }}</p>
    <div class="col-span-3 flex items-center justify-end gap-2">
      <p v-if="summary && !draftError" class="mr-auto text-sm text-muted-foreground" data-quick-summary>Will appear as {{ summary }}</p>
      <Button type="button" variant="ghost" :disabled="busy" @click="emit('cancel')">Cancel</Button>
      <Button id="quick-save" type="submit" :disabled="busy">{{ busy ? 'Adding…' : 'Add service' }}</Button>
    </div>
  </form>
</template>
