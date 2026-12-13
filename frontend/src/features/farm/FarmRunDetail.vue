<script setup lang="ts">
import { ref, watch } from 'vue'
import type { FarmRunDetail } from './types'
import { date } from '@/shared/format'
import { runStatusLabel, exitCodeLabel, targetFlagLabel } from './runTime'
import { Button } from '@/components/ui/button'
import FarmLogStream from './FarmLogStream.vue'
const props = defineProps<{ run: FarmRunDetail; loading: boolean }>()
const outputOpen = ref(false)
watch(() => props.run.id, () => { outputOpen.value = false })
</script>
<template>
  <section class="space-y-3 rounded border p-4" aria-live="polite">
    <dl class="grid gap-2 text-sm sm:grid-cols-2"><div><dt class="text-muted-foreground">State</dt><dd>{{ runStatusLabel(run.status) }}{{ loading ? ' · refreshing…' : '' }}</dd></div><div><dt class="text-muted-foreground">Exit code</dt><dd>{{ exitCodeLabel(run.exit_code) }}</dd></div><div><dt class="text-muted-foreground">Created</dt><dd>{{ date(run.created_at) }}</dd></div><div><dt class="text-muted-foreground">Started / finished</dt><dd>{{ run.started_at ? date(run.started_at) : 'Not started' }} / {{ run.finished_at ? date(run.finished_at) : 'Not finished' }}</dd></div><div v-if="run.service_id"><dt class="text-muted-foreground">Service</dt><dd>{{ run.service_name??run.service_id }}</dd></div><div v-if="run.team_ids?.length"><dt class="text-muted-foreground">Teams</dt><dd>{{run.teams?.map(team=>team.name).join(', ')||run.team_ids.join(', ')}}</dd></div></dl>
    <p class="text-sm">Flags found: <strong>{{run.new_flags??0}} new</strong> · <strong>{{run.existing_flags??0}} duplicate</strong></p>
    <p v-if="run.flag_counts_complete===false" class="text-sm text-muted-foreground">Historical counts are partial: duplicate observations were not recorded before this update.</p>
    <ul v-if="run.flag_counts?.length" class="space-y-1 text-sm"><li v-for="item in run.flag_counts" :key="item.target_id">{{targetFlagLabel(item.target_id, run.teams)}} · {{item.new_flags}} new · {{item.existing_flags}} existing</li></ul>
    <Button variant="outline" :aria-expanded="outputOpen" @click="outputOpen = !outputOpen">{{ outputOpen ? 'Hide output' : 'Open output' }}</Button>
    <div v-if="outputOpen" class="space-y-4">
      <p class="text-sm text-muted-foreground">Standard output and standard error stream live while the run is active. Output is paged in 64 KiB views and continues past 1 MiB; older retained output is available through the navigation buttons.</p>
      <FarmLogStream :run-id="run.id" stream="stdout" />
      <FarmLogStream :run-id="run.id" stream="stderr" />
    </div>
  </section>
</template>
