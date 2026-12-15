<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Checkbox } from '@/components/ui/checkbox'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { requestSummary,serviceColor,transportLabel,type Flow } from './traffic'
import { provenanceBadges } from './provenance'
import { elementVisible, isEditableTarget, nextStreamIndex, type StreamKey } from './sessionKeys'
import { resolveServiceColors } from '@/features/services/colors'
const props=defineProps<{rows:Flow[];showBlocked:boolean;favoritesOnly?:boolean;services:{id:string;name:string;color?:string|null}[];service:string;selected:string;loading:boolean;more:boolean;filterSelection:string[];filterSelectionService:string;historical?:boolean}>()
const emit=defineEmits<{service:[value:string];showBlocked:[value:boolean];favoritesOnly:[value:boolean];error:[message:string];select:[flow:Flow];refresh:[];more:[];newer:[];newest:[];toggleFilter:[flow:Flow,checked:boolean]}>()
const search=ref('')
const listEl=ref<HTMLElement>()
const colors=computed(()=>resolveServiceColors(props.services))
function color(id:string){return colors.value[id]??serviceColor(id)}
const visible=computed(()=>props.rows.filter(f=>`${f.client} ${f.destination} ${f.flow_id} ${requestSummary(f)}`.toLowerCase().includes(search.value.toLowerCase())))
function serviceName(id:string):string{return props.services.find(s=>s.id===id)?.name||id}
function provenanceLine(flow:Flow):string {
 const badges=provenanceBadges(flow)
 return badges.source==='Source: not reported'&&badges.coverage==='Unknown'?'':`${badges.source} · ${badges.coverage}`
}
/**
 * Replaced history pages start reading from the top: the previous scroll
 * position belongs to a page that no longer exists.
 */
watch(()=>props.loading,(loading,wasLoading)=>{
 if(loading||!wasLoading)return
 if(listEl.value)listEl.value.scrollTop=0
})
/** Ctrl+Up/Down/Home/End move focus across stream cards and scroll them into view. */
function onKeydown(event:KeyboardEvent){
 if(!(event.ctrlKey||event.metaKey))return
 const key=event.key
 if(key!=='ArrowUp'&&key!=='ArrowDown'&&key!=='Home'&&key!=='End')return
 const container=listEl.value
 if(!container||!elementVisible(container))return
 if(isEditableTarget(event.target))return
 const cards=[...container.querySelectorAll<HTMLElement>('button[data-flow-id]')]
 const current=cards.findIndex(card=>card===document.activeElement)
 const next=nextStreamIndex(key as StreamKey,cards.length,current)
 if(next===undefined)return
 event.preventDefault()
 const card=cards[next]
 card?.focus()
 card?.scrollIntoView({block:'nearest'})
}
</script>
<template>
 <aside id="traffic-sessions" aria-label="Traffic streams" class="flex w-full min-h-0 flex-col border-b max-md:h-96 max-md:shrink-0 md:border-b-0 md:border-r">
  <div class="space-y-2 border-b p-3">
   <div class="space-y-1"><Label for="traffic-service">Service</Label><Select :model-value="service" @update:model-value="emit('service',String($event))"><SelectTrigger id="traffic-service" class="h-8"><SelectValue placeholder="All services" /></SelectTrigger><SelectContent><SelectItem value="all">All services</SelectItem><SelectItem v-for="s in services" :key="s.id" :value="s.id"><span aria-hidden="true" class="mr-2 inline-block size-2 rounded-full" :style="{backgroundColor:color(s.id)}"></span>{{s.name}}</SelectItem></SelectContent></Select></div>
   <label class="flex items-center gap-2 text-sm"><Checkbox id="traffic-show-blocked" :model-value="showBlocked" @update:model-value="emit('showBlocked',$event===true)" />Show blocked</label>
   <label class="flex items-center gap-2 text-sm"><Checkbox id="traffic-favourites-only" :model-value="favoritesOnly??false" @update:model-value="emit('favoritesOnly',$event===true)" />Favourites only</label>
   <Input v-model="search" aria-label="Find stream" placeholder="Find path, address or stream…" class="h-8" />
   <div class="flex items-center justify-between"><span class="text-xs text-muted-foreground">{{rows.length}} streams loaded</span><Button size="sm" variant="ghost" class="h-7" :disabled="loading" @click="emit('refresh')">{{loading?'Loading…':'Refresh'}}</Button></div>
  </div>
  <div ref="listEl" class="min-h-0 flex-1 overflow-y-auto p-2" aria-label="Streams" @keydown="onKeydown">
   <div v-for="flow in visible" :key="flow.flow_id" data-stream-card class="relative mb-2 rounded-md border border-l-4" :style="{borderLeftColor:color(flow.service_id)}" :class="selected===flow.flow_id?'bg-accent':flow.has_flag?'bg-amber-500/10 ring-1 ring-inset ring-amber-500/60':''">
   <Checkbox :model-value="filterSelection.includes(flow.flow_id)" :disabled="Boolean(filterSelectionService && filterSelectionService!==flow.service_id) || (filterSelection.length>=50 && !filterSelection.includes(flow.flow_id))" :aria-label="'Select stream for filter ' + flow.flow_id" class="absolute right-3 top-3 z-10" @update:model-value="value => emit('toggleFilter',flow,value===true)" />
   <Button :data-flow-id="flow.flow_id" :data-service-id="flow.service_id" :data-transport="flow.transport" :data-has-flag="flow.has_flag" :data-blocked="flow.blocked"   :aria-pressed="selected===flow.flow_id" :variant="selected===flow.flow_id?'secondary':'ghost'" class="h-auto w-full min-w-0 flex-col items-start justify-start gap-1 whitespace-normal py-2 pl-3 pr-10 text-left font-normal" @click="emit('select',flow)">
    <span v-if="requestSummary(flow)" class="block w-full truncate font-mono text-sm font-medium">{{ requestSummary(flow) }}</span>
    <span class="block w-full min-w-0 space-y-0.5"><span class="flex items-center justify-between gap-2"><span class="truncate font-mono text-xs" :class="flow.transport===1?'text-red-300':flow.transport===2?'text-blue-300':''" :title="transportLabel(flow.transport)==='TCP'?'Client (TCP)':'Client (UDP)'">{{flow.client}}</span><span v-if="flow.has_flag" class="shrink-0 font-medium text-amber-500" title="This stream contains text matching the flag pattern">Contains flag</span><span v-if="flow.blocked" class="shrink-0 font-medium text-destructive">Blocked</span><span class="text-[10px] text-muted-foreground">{{flow.state}}</span></span><span class="block truncate font-mono text-xs text-muted-foreground">→ {{flow.destination}}</span><span class="flex justify-between gap-2 text-[10px] text-muted-foreground"><span class="truncate">{{transportLabel(flow.transport)}} · {{serviceName(flow.service_id)}}</span><span>{{flow.started.slice(11,19)}}</span></span><span v-if="provenanceLine(flow)" class="flex flex-wrap gap-1 text-[10px] text-muted-foreground" data-capture-provenance><span>{{provenanceLine(flow)}}</span></span></span>
   </Button>
   </div>
   <p v-if="!loading&&!visible.length" class="p-4 text-sm text-muted-foreground">{{rows.length?'No streams match your search.':'No streams for this service yet. Streams appear as soon as traffic flows.'}}</p>
  </div>
  <div v-if="historical||more" class="flex shrink-0 flex-wrap gap-1 border-t p-2">
   <Button v-if="more" variant="outline" size="sm" class="flex-1" :disabled="loading" @click="emit('more')">Older streams</Button>
   <Button v-if="historical" variant="outline" size="sm" class="flex-1" :disabled="loading" @click="emit('newer')">Newer streams</Button>
   <Button v-if="historical" variant="ghost" size="sm" class="flex-1" :disabled="loading" @click="emit('newest')">Newest streams</Button>
  </div>
 </aside>
</template>
