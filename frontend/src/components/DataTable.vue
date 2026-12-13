<script setup lang="ts" generic="T extends object">
import { Table, TableHeader, TableRow, TableHead, TableBody, TableCell } from '@/components/ui/table'
import { computed } from 'vue'
import {displayCell} from '@/shared/users/directory'
const props = defineProps<{ columns: {key:string;label:string;aria?:string}[]; rows: T[] }>()
const entries = computed(() => props.rows.map(row => ({ row, values: row as Record<string, unknown> })))
</script>
<template>
 <div class="overflow-x-auto rounded-md border">
  <Table><TableHeader><TableRow><TableHead v-for="column in columns" :key="column.key" :aria-label="column.label ? undefined : (column.aria ?? column.key)"><template v-if="column.label">{{column.label}}</template></TableHead></TableRow></TableHeader>
   <TableBody><TableRow v-for="(entry,index) in entries" :key="`${entry.values.id ?? entry.values.flow_id ?? ''}:${index}`">
    <TableCell v-for="column in columns" :key="column.key" class="align-top whitespace-normal">
     <slot :name="`cell-${column.key}`" :row="entry.row" :column="column" :value="entry.values[column.key]">
      <slot name="cell" :row="entry.row" :column="column" :value="entry.values[column.key]">{{displayCell(entry.values[column.key],column.key)}}</slot>
     </slot>
    </TableCell>
   </TableRow><TableRow v-if="!rows.length"><TableCell :colspan="columns.length" class="h-20 text-center text-muted-foreground">No records.</TableCell></TableRow></TableBody>
  </Table>
 </div>
</template>
