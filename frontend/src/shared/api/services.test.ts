import { expect, test } from 'bun:test'
import { listServices } from './services'

test('a newly added service past the first 100 is available in service pickers', async () => {
  const status = { revision: 101, applied_revision: 100, apply_status: 'pending' }
  const first = Array.from({ length: 100 }, (_, i) => ({ id: `shop-${i}` }))
  const result = await listServices(async path => {
    if (path === '/services?limit=100') return { ...status, items: first, next_cursor: 'shop-99' }
    if (path === '/services?limit=100&after=shop-99') return { ...status, items: [{ id: 'store' }] }
    throw new Error(`Unexpected request: ${path}`)
  })
  expect(result.items).toEqual([...first, { id: 'store' }])
  expect(result.revision).toBe(101)
  expect(result.next_cursor).toBeFalsy()
})
