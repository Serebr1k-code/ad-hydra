<script setup lang="ts">
import { computed } from 'vue'
import { frameView } from './frameView'
import type { Message } from './traffic'
const props = defineProps<{ message: Message }>()
const view = computed(() => frameView(props.message))
</script>
<template>
 <section v-if="view" data-frame-message class="space-y-1" :aria-label="view.error ? 'Framing error' : 'Framed stream data'">
  <p v-if="view.error" role="alert" class="text-sm text-destructive" data-frame-error>{{ view.error }}</p>
  <p v-if="view.facts.length" class="text-xs text-muted-foreground" data-frame-facts>{{ view.facts.join(' · ') }}</p>
 </section>
</template>
