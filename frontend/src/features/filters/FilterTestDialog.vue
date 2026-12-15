<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { api, errorMessage } from '@/shared/api/client'
import type { Page } from '@/generated/contracts'
import { flowRows, requestSummary, type Flow } from '@/features/traffic/traffic'
import { previewSaved, previewVerdict } from './previewApi'
import type { FilterRule } from './filterState'

const props = defineProps<{ open: boolean; filter: FilterRule | null; serviceName: string }>()
const emit = defineEmits<{ 'update:open': [value: boolean] }>()
const flows = ref<Flow[]>([])
const loading = ref(false)
const loadError = ref('')
const flowId = ref('')
const testing = ref(false)
const verdict = ref('')
const hits = ref<number | null>(null)
const testError = ref('')
const isOpen = computed({ get: () => props.open, set: value => emit('update:open', value) })
const flowLabel = (flow: Flow) => `${requestSummary(flow) || flow.client} · ${flow.started} · ${flow.state}`
let generation = 0
watch(flowId, () => {
  verdict.value = testError.value = ''
  hits.value = null
})

watch(() => props.open, async open => {
  const current = ++generation
  testing.value = false
  verdict.value = ''
  hits.value = null
  testError.value = ''
  loadError.value = ''
  flowId.value = ''
  flows.value = []
  if (!open || !props.filter) return
  loading.value = true
  try {
    const page = await api<Page>(`/traffic/flows?service_id=${encodeURIComponent(props.filter.service_id)}&limit=25&newest_first=true&include_blocked=true`)
    if (current !== generation) return
    flows.value = flowRows(page).slice(0, 25)
    flowId.value = (flows.value.find(flow => flow.closed) ?? flows.value[0])?.flow_id ?? ''
  } catch (cause) { if (current === generation) loadError.value = errorMessage(cause) }
  finally { if (current === generation) loading.value = false }
})

async function run() {
  if (!props.filter || !flowId.value || testing.value) return
  testing.value = true
  const current = generation
  verdict.value = ''
  hits.value = null
  testError.value = ''
  try {
    const response = await previewSaved(api, props.filter.id, flowId.value)
    if (current !== generation) return
    const result = response.results.find(item => item.flow_id === flowId.value)
    if (!result) { testError.value = 'The stream could not be tested right now.'; return }
    verdict.value = previewVerdict(result, props.filter.mode)
    if (result.matched) hits.value = result.matched_messages
  } catch (cause) { if (current === generation) testError.value = `Test unavailable: ${errorMessage(cause)}` }
  finally { if (current === generation) testing.value = false }
}
</script>

<template>
  <Dialog v-model:open="isOpen">
    <DialogContent class="max-w-lg">
      <DialogHeader>
        <DialogTitle>Test filter</DialogTitle>
        <DialogDescription>Runs the saved rule against a stored stream. Nothing is changed.</DialogDescription>
      </DialogHeader>
      <div class="space-y-4 text-sm">
        <div class="flex flex-wrap gap-x-6 gap-y-1 text-muted-foreground">
          <span>Service: <span class="text-foreground">{{ serviceName }}</span></span>
          <span>Recorded hits: <span class="tabular-nums text-foreground">{{ filter?.hit_count ?? 0 }}</span></span>
        </div>
        <p v-if="loading" role="status">Loading recent streams…</p>
        <p v-else-if="loadError" role="alert" class="text-destructive">Stream list unavailable: {{ loadError }}</p>
        <p v-else-if="!flows.length" class="text-muted-foreground">No recent streams for this service. Capture some traffic first, then test.</p>
        <template v-else>
          <div class="space-y-2">
            <label class="text-sm font-medium" for="test-flow">Stream</label>
            <Select v-model="flowId" :disabled="testing">
              <SelectTrigger id="test-flow" class="w-full"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem v-for="flow in flows" :key="flow.flow_id" :value="flow.flow_id" class="max-w-md">
                  <span class="block truncate text-xs" :title="flow.flow_id">{{ flowLabel(flow) }}</span>
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
          <Button type="button" :disabled="testing || !flowId" @click="run">{{ testing ? 'Testing…' : 'Run test' }}</Button>
          <p v-if="verdict" role="status">Result: {{ verdict }}<template v-if="hits !== null"> · Matched messages: <span class="tabular-nums">{{ hits }}</span></template></p>
          <p v-if="testError" role="alert" class="text-destructive">{{ testError }}</p>
        </template>
      </div>
      <DialogFooter><Button type="button" variant="outline" @click="isOpen = false">Close</Button></DialogFooter>
    </DialogContent>
  </Dialog>
</template>
