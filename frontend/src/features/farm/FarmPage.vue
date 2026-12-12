<script setup lang="ts">
import { onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import type { Exploit, FarmService, FarmTeam } from '@/generated/contracts'
import type { FarmPage, FarmRun, FarmRunDetail } from './types'
import { api } from '@/shared/api/client'
import { catalog } from './farmApi'
import { exploitDto } from './farmDto'
import { friendlyError } from './errors'
import { nextRunEstimate, scheduleLabel } from './schedule'
import { formatVersions, runtimeLabel, versionSummary } from './versions'
import { runStatusLabel } from './runTime'
import { date } from '@/shared/format'
import DisclosureSection from '@/components/DisclosureSection.vue'
import DataTable from '@/components/DataTable.vue'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import FarmCatalog from './FarmCatalog.vue'
import ExploitForm from './ExploitForm.vue'
import FarmRuns from './FarmRuns.vue'
import FarmEffectiveness from './FarmEffectiveness.vue'
import FarmRunDetailView from './FarmRunDetail.vue'
import SampleScratchpad from './SampleScratchpad.vue'
import {Dialog,DialogContent,DialogHeader,DialogTitle,DialogDescription} from '@/components/ui/dialog'
const empty = <T,>(): FarmPage<T> => ({ items: [], next_cursor: null })
const services = ref<FarmService[]>([]), teams = ref<FarmTeam[]>([])
const exploits = ref(empty<Exploit>()), runs = ref(empty<FarmRun>())
const runsOpen=ref(false)
const selectedExploit = ref<Exploit | null>(null), selectedTeams = reactive<Record<string, string>>({})
const cursors = reactive({ exploits: '', runs: '' })
const busy = ref(false), loading = ref(true), error = ref(''), notice = ref('')
const detail = ref<FarmRunDetail | null>(null), detailLoading = ref(false), requestedDetail = ref('')
const versionRows = ref<ReturnType<typeof formatVersions>>([]), versionTitle = ref(''), versionRuntime = ref('')
const nowSeconds = ref(Date.now() / 1000)
const keys = new Map<string, string>()
let detailRefreshUntil = 0
let logTrigger:HTMLElement|null=null
let mounted = true, polling = false, timer: ReturnType<typeof setInterval> | undefined
const exploitColumns = [{ key: 'name', label: 'Exploit' }, { key: 'service', label: 'Service' }, { key: 'enabled', label: 'Enabled' }, { key: 'schedule', label: 'Schedule' }, { key: 'actions', label: 'Actions' }]
const query = (kind: 'exploits' | 'runs') => cursors[kind] ? `?after=${encodeURIComponent(cursors[kind])}` : ''
async function load() {
  const result = await Promise.all([catalog<FarmService>('services'), catalog<FarmTeam>('teams'), api<FarmPage<Exploit>>(`/farm/exploits${query('exploits')}`), api<FarmPage<FarmRun>>(`/farm/runs${query('runs')}`)])
  if (mounted) [services.value, teams.value, exploits.value, runs.value] = result
}
async function action(work: () => Promise<unknown>, reload = true, verb = 'complete the request') {
  if (busy.value) return
  busy.value = true; error.value = ''; notice.value = ''
  try { await work(); if (reload) await load() }
  catch (e) { if (mounted) error.value = friendlyError(e, verb) }
  finally { busy.value = false; loading.value = false }
}
function saved() { selectedExploit.value = null; void action(load, false, 'load the farm') }
function toggleExploit(e: Exploit) { void action(() => api('/farm/exploits', 'PUT', exploitDto({ ...e, enabled: !e.enabled })), true, 'update the exploit') }
function remove(e: Exploit) {
  const loses = `Its saved source versions and the link to run history are removed. This cannot be undone.`
  if (!window.confirm(`Delete exploit “${e.name}”? ${loses}`)) return
  void action(() => api(`/farm/exploits/${encodeURIComponent(e.id)}?revision=${e.revision}`, 'DELETE'), true, 'delete the exploit')
}
function allowedTeams(exploit: Exploit) { return teams.value.filter(team => team.enabled && (!(exploit.team_ids?.length) || exploit.team_ids.includes(team.id))) }
function nextDue(exploit: Exploit): string {
  const due = nextRunEstimate(exploit, Math.floor(nowSeconds.value))
  if (due === null) return ''
  const seconds = Math.max(0, Math.round(due - nowSeconds.value))
  return seconds < 90 ? `in ~${seconds}s` : `in ~${Math.round(seconds / 60)}m`
}
function enqueue(e: Exploit) {
  const team = selectedTeams[e.id] || 'all'
  void idempotent(`run:${e.id}:${e.revision}:${team}`, '/farm/runs', { exploit_id: e.id, revision: e.revision, ...(team === 'all' ? {} : { team_id: team }) }, true, 'start the test run')
}
async function idempotent(operation: string, path: string, body: unknown = null, firstRuns = false, verb = 'complete the request') {
  await action(async () => {
    const key = keys.get(operation) ?? crypto.randomUUID()
    keys.set(operation, key)
    await api(path, 'POST', body, true, { 'Idempotency-Key': key })
    keys.delete(operation)
    if (firstRuns) { cursors.runs = ''; runsOpen.value=true }
  }, true, verb)
}
function retry(run: FarmRun) { void idempotent(`retry:${run.id}`, `/farm/runs/${encodeURIComponent(run.id)}/retry`, null, true, 'queue the retry') }
function cancel(run: FarmRun) { void action(() => api(`/farm/runs/${encodeURIComponent(run.id)}/cancel`, 'POST'), true, 'cancel the run') }
async function readDetail(id: string) {
  detailLoading.value = true
  try {
    const value = await api<FarmRunDetail>(`/farm/runs/${encodeURIComponent(id)}`)
    if (mounted && requestedDetail.value === id) {
      detail.value = value
      if (['queued', 'running'].includes(value.status)) detailRefreshUntil = Date.now() + 10000
    }
  } finally { detailLoading.value = false }
}
function showLogs(run: Pick<FarmRun, 'id'>) { logTrigger=document.activeElement instanceof HTMLElement?document.activeElement:null;detail.value=null;detailRefreshUntil = Date.now() + 10000; requestedDetail.value = run.id; void action(() => readDetail(run.id), false, 'open the run detail') }
function closeLogs() { requestedDetail.value = ''; detail.value = null }
function restoreLogFocus(event:Event){if(logTrigger?.isConnected){event.preventDefault();logTrigger.focus()}}
function showVersions(e: Exploit) {
  void action(async () => {
    const value = await api<unknown>(`/farm/exploits/${encodeURIComponent(e.id)}/versions`)
    versionRows.value = formatVersions(value, e.version)
    versionRuntime.value = e.manifest.runtime
    versionTitle.value = `Versions: ${e.name}`
  }, false, 'load the version history')
}
function next(kind: 'exploits' | 'runs') {
  const page = kind === 'exploits' ? exploits.value : runs.value
  if (!page.next_cursor) return
  cursors[kind] = page.next_cursor
  void action(load, false)
}
function first(kind: 'exploits' | 'runs') { cursors[kind] = ''; void action(load, false) }
function cleanup() {
  void action(async () => {
    const result = await api<{ deleted: number }>('/farm/runs?older_than_days=7', 'DELETE')
    cursors.runs = ''; notice.value = `Removed ${result.deleted} completed runs under the retention policy (7 days, 1,000 runs, 64 MiB compressed).`
  }, true, 'apply the retention policy')
}
async function poll() {
  if (!mounted || polling || busy.value || (!runsOpen.value && !requestedDetail.value)) return
  polling = true
  try {
    nowSeconds.value = Date.now() / 1000
    const cursor = cursors.runs
    const result = await api<FarmPage<FarmRun>>(`/farm/runs${query('runs')}`)
    if (mounted && cursor === cursors.runs) runs.value = result
    // Cancellation is terminal before the worker finishes draining its output pipes.
    if (detail.value && (['queued', 'running'].includes(detail.value.status) || Date.now() < detailRefreshUntil)) await readDetail(detail.value.id)
  } catch (e) { if (mounted) error.value = friendlyError(e, 'refresh the runs') }
  finally { polling = false }
}
watch(runsOpen,open=>{if(open)void action(load,false,'load the farm')})
onMounted(() => { void action(load, false, 'load the farm'); timer = setInterval(() => { nowSeconds.value = Date.now() / 1000; void poll() }, 2000) })
onUnmounted(() => { mounted = false; if (timer) clearInterval(timer) })
</script>
<template>
  <div class="space-y-6">
    <header><h1 class="text-2xl font-semibold">Exploit farm</h1><p class="text-muted-foreground">Work top to bottom: add teams and services, add exploits, then start test runs. Exploits with a schedule run automatically and their flags land in the flag queue.</p></header>
    <div class="flex flex-wrap items-center gap-3"><Button as-child variant="outline"><RouterLink to="/flags">Flag queue / submitter</RouterLink></Button><p class="text-sm text-muted-foreground">The flag regex from Settings extracts matches from Farm output and queues captures automatically.</p></div>
    <p v-if="error" role="alert" class="text-destructive">{{ error }}</p><p v-if="notice" role="status">{{ notice }}</p><p v-if="loading" role="status">Loading farm…</p>
    <FarmCatalog kind="services" :items="services" @saved="action(load, false, 'load the farm')" />
    <FarmCatalog kind="teams" :items="teams" @saved="action(load, false, 'load the farm')" />
    <ExploitForm :exploit="selectedExploit" :services="services" :teams="teams" @saved="saved" @cancel="selectedExploit = null" />
    <section class="space-y-3"><h2 class="text-lg font-semibold">Exploits</h2>
      <p class="text-sm text-muted-foreground">A <strong>Test run</strong> is a normal run started by hand: it is recorded in Run history like any other run. Scheduled exploits also run on their own.</p>
      <template v-if="exploits.items.length">
      <DataTable :columns="exploitColumns" :rows="exploits.items">
        <template #cell-service="{ row }">{{ services.find(s => s.id === row.service_id)?.name ?? (row.service_id || 'Legacy targets') }}</template>
        <template #cell-schedule="{ row }"><div>{{ scheduleLabel(row.interval_seconds) }}</div><div v-if="nextDue(row)" class="text-sm text-muted-foreground">Next run: {{ nextDue(row) }}</div></template>
        <template #cell-actions="{ row }"><div class="flex flex-wrap items-center gap-2"><Button variant="outline" :disabled="busy" @click="selectedExploit = row">Edit</Button><Button variant="outline" :disabled="busy" @click="toggleExploit(row)">{{ row.enabled ? 'Disable' : 'Enable' }}</Button><Button variant="outline" :disabled="busy" @click="showVersions(row)">Versions</Button>
          <div v-if="row.service_id"><Label class="sr-only" :for="`run-team-${row.id}`">Team for {{ row.name }}</Label><Select :model-value="selectedTeams[row.id] || 'all'" @update:model-value="selectedTeams[row.id] = String($event)" :disabled="busy"><SelectTrigger :id="`run-team-${row.id}`" class="w-44"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="all">All teams</SelectItem><SelectItem v-for="team in allowedTeams(row)" :key="team.id" :value="team.id">{{ team.name }}</SelectItem></SelectContent></Select></div>
          <Button variant="outline" :disabled="busy || !row.enabled" @click="enqueue(row)">Test run</Button><Button variant="outline" :disabled="busy" @click="remove(row)">Delete</Button></div></template>
      </DataTable>
      </template>
      <p v-else class="text-sm text-muted-foreground">No exploits yet. Save your first exploit with the form above — upload a file or paste its code.</p>
      <div class="flex gap-2"><Button v-if="cursors.exploits" variant="outline" :disabled="busy" @click="first('exploits')">First exploits</Button><Button v-if="exploits.items.length === 100 && exploits.next_cursor" variant="outline" :disabled="busy" @click="next('exploits')">Next exploits</Button></div>
    </section>
    <FarmEffectiveness :services="services" @logs="id=>showLogs({id})" />
    <DisclosureSection v-model:open="runsOpen" title="Run history" :description="`${runs.items.length} runs on this page`">
    <FarmRuns :runs="runs.items" :busy="busy" @refresh="action(load, false, 'load the farm')" @logs="showLogs" @cancel="cancel" @retry="retry" />
    <p class="text-sm text-muted-foreground">Runs refresh every 2 seconds, newest first. Compressed logs are retained for 7 days, with at most 1,000 completed runs, paged output with no 1 MiB capture cap, and a total compressed disk budget of 64 MiB. Older output rotates when the shared budget is full. New/existing counts are distinct flag values per target process; * marks partial historical counts.</p>
    <div class="flex flex-wrap gap-2"><Button v-if="cursors.runs" variant="outline" :disabled="busy" @click="first('runs')">Newest runs</Button><Button v-if="runs.items.length === 100 && runs.next_cursor" variant="outline" :disabled="busy" @click="next('runs')">Older runs</Button><Button variant="outline" :disabled="busy" @click="cleanup">Apply log retention policy</Button></div>
    </DisclosureSection>
    <SampleScratchpad />
    <Dialog :open="Boolean(requestedDetail)" @update:open="open=>{if(!open)closeLogs()}">
      <DialogContent class="max-h-[90vh] w-[calc(100%_-_2rem)] max-w-5xl overflow-y-auto" @close-auto-focus="restoreLogFocus">
        <DialogHeader><DialogTitle>Run detail</DialogTitle><DialogDescription>Status, teams and flags found for one run.</DialogDescription></DialogHeader>
        <p v-if="detailLoading&&!detail" role="status">Loading run detail…</p>
        <p v-if="error" role="alert" class="text-destructive">{{error}}</p>
        <FarmRunDetailView v-if="detail" :run="detail" :loading="detailLoading" />
        <Button variant="outline" @click="closeLogs">Close</Button>
      </DialogContent>
    </Dialog>
    <section v-if="versionTitle" class="space-y-2"><div class="flex items-center justify-between"><h2 class="text-lg font-semibold">{{ versionTitle }}</h2><Button variant="outline" @click="versionTitle = ''">Close versions</Button></div>
      <p class="text-sm text-muted-foreground">Runtime: {{ runtimeLabel(versionRuntime) }}. The fingerprint is the start of the file's SHA-256 checksum.</p>
      <ul class="space-y-2">
        <li v-for="row in versionRows" :key="row.version" class="rounded border p-3 text-sm" :class="row.current ? 'font-medium' : ''">{{ versionSummary(row, versionRuntime, date) }}</li>
      </ul>
      <p v-if="!versionRows.length" class="text-sm text-muted-foreground">No saved versions. Save the exploit with a source file or pasted code to create one.</p>
    </section>
  </div>
</template>
