<script setup lang="ts">
import { computed, inject } from 'vue'
import { flagSegments, trafficFlagPattern } from './flagPattern'

const props = defineProps<{ text: string }>()
const pattern = inject(trafficFlagPattern, undefined)
const parts = computed(() => flagSegments(props.text, pattern?.value))
</script>
<template>
  <template v-for="(part, index) in parts" :key="index"><mark v-if="part.flag" class="rounded-sm bg-amber-500/25 text-amber-200">{{ part.text }}</mark><template v-else>{{ part.text }}</template></template>
</template>
