import type { ListResponse } from '@/generated/contracts'

type ServiceList<T> = Omit<ListResponse, 'items'> & { items: T[] }

export async function listServices<T = Record<string, unknown>>(read: (path: string) => Promise<ServiceList<T>>) {
  // Core accepts at most 128 services, with at most 100 per page.
  const first = await read('/services?limit=100')
  if (!first.next_cursor) return first
  const second = await read(`/services?limit=100&after=${encodeURIComponent(first.next_cursor)}`)
  if (second.revision !== first.revision) throw new Error('Services changed while loading. Refresh and try again. (S03)')
  return { ...first, items: [...first.items, ...second.items], next_cursor: null }
}
