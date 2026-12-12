<script setup lang="ts">
import { computed, onUnmounted, ref } from 'vue'
import { analyzeJson, SAMPLE_LIMIT_BYTES } from './sampleScratchpad'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'

// Local-only scratchpad for pasted synthetic sample output. The text lives in
// component memory only: no execution, no network/API calls, no upload, no
// autosave or localStorage, and it is cleared when the component unmounts.
// Diagnostics cover JSON only.

const text = ref('')
const analysis = computed(() => analyzeJson(text.value))
const overLimit = computed(() => !analysis.value.ok && analysis.value.limit)

onUnmounted(() => { text.value = '' })
function clear() { text.value = '' }
</script>
<template>
  <section class="space-y-3 rounded border p-4">
    <h2 class="text-lg font-semibold">Sample scratchpad</h2>
    <p class="text-sm text-muted-foreground">Paste synthetic sample output to inspect JSON formatting locally. Text stays in this page's memory only: it is never executed, uploaded or saved, and it is discarded when you leave the page.</p>
    <div class="space-y-1">
      <Label for="sample-scratchpad-input">Sample text (JSON syntax check only)</Label>
      <Textarea id="sample-scratchpad-input" v-model="text" class="font-mono" rows="8" placeholder='{"example": "paste sample output here"}' />
      <p class="text-xs text-muted-foreground" :class="{ 'text-destructive': overLimit }">{{ text.length }} characters · limit {{ SAMPLE_LIMIT_BYTES }} bytes (64 KiB){{ overLimit ? ' — over the limit, not analyzed' : '' }}</p>
    </div>
    <p v-if="analysis.ok" role="status" class="text-sm">Valid JSON.</p>
    <p v-else-if="overLimit" role="alert" class="text-destructive text-sm">{{ analysis.message }}</p>
    <p v-else-if="text.trim().length" role="alert" class="text-destructive text-sm">{{ analysis.message }}{{ analysis.position >= 0 ? ` (near character ${analysis.position + 1})` : '' }}</p>
    <div v-if="analysis.ok" class="space-y-1">
      <Label for="sample-scratchpad-pretty">Pretty-printed JSON</Label>
      <pre id="sample-scratchpad-pretty" class="max-h-96 overflow-auto rounded border p-3 text-sm font-mono whitespace-pre-wrap break-all">{{ analysis.pretty }}</pre>
    </div>
    <Button variant="outline" :disabled="!text" @click="clear">Clear sample</Button>
  </section>
</template>
