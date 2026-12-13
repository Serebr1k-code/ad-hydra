<script setup lang="ts">
import type { FlagView } from '@/generated/contracts'
import { flagStateLabel } from './flagStates'
import { flagCategoryLabel, triageLabel } from '@/shared/labels'
import DataTable from '@/components/DataTable.vue'
import { Button } from '@/components/ui/button'
import { date } from '@/shared/format'
defineProps<{ flags: FlagView[]; serviceNames: Record<string,string>; busy: boolean }>()
const emit = defineEmits<{ submit: [flag: FlagView]; triage: [flag: FlagView, resolution: string] }>()
const columns = [{ key: 'service_id', label: 'Service' }, { key: 'state', label: 'Sending' }, { key: 'category', label: 'Source' }, { key: 'value', label: 'Flag' }, { key: 'target_id', label: 'Target' }, { key: 'run_id', label: 'Run' }, { key: 'initiated_by', label: 'Found by' }, { key: 'created_at', label: 'Found at' }, { key: 'actions', label: 'Actions' }]
</script>
<template>
  <section class="space-y-3"><h2 class="text-lg font-semibold">Flags</h2>
    <DataTable :columns="columns" :rows="flags">
      <template #cell-service_id="{ row }">{{serviceNames[row.service_id??'']??row.service_id??'Unspecified'}}</template>
      <template #cell-state="{ row }"><span>{{flagStateLabel(row.state)}}</span><span v-if="flagStateLabel(row.state)!==row.state" class="block text-xs text-muted-foreground">{{row.state}}</span></template>
      <template #cell-category="{ row }">{{flagCategoryLabel(row.category)}}</template>
      <template #cell-value="{ row }"><span class="whitespace-pre-wrap break-all font-mono">{{row.value}}</span></template>
      <template #cell-created_at="{ row }">{{ date(row.created_at) }}</template>
      <template #cell-actions="{ row }">
        <Button v-if="row.category === 'captured' && row.triage !== 'own_exposed'" variant="outline" :disabled="busy" @click="emit('submit', row)">{{row.state==='failed'?'Resubmit':'Send now'}}</Button>
        <div v-else-if="row.category === 'unknown' && !row.triage" class="flex flex-wrap gap-2"><Button v-for="resolution in ['dismissed', 'captured']" :key="resolution" variant="outline" :disabled="busy" @click="emit('triage', row, resolution)">{{ triageLabel(resolution) }}</Button></div>
        <span v-else>{{ triageLabel(row.triage) || 'Defensive finding' }}</span>
      </template>
    </DataTable>
  </section>
</template>
