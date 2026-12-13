import { expect, test } from 'bun:test'
import { useTrafficSearch } from '../src/features/traffic/useTrafficSearch'
import type { SearchPage } from '../src/features/traffic/liveSocket'

function page(i: number, continuation = false): SearchPage {
  return {
    items: [{ flow_id: `f${i}`, kind: 'flow', occurred_ms: i, service_id: 's', snippet: 'test' }],
    coverage: { scanned: 20, truncated: continuation, continuation, undecodable: 0, decoded_only: false, raw_history_searched: true },
    next_cursor: `next${i}`,
  }
}

test('a later search window can be browsed beyond 500 results and revisited', () => {
  const search = useTrafficSearch()
  search.start({ q: 'sample', flow_id: 'a', scope: 'messages' })
  for (let i=0; i<505; i++) {
    search.receive(page(i))
    expect(search.next()).toMatchObject({ after: `next${i}`, flow_id: 'a' })
  }
  search.receive(page(505))
  expect(search.result.value?.items.map(hit => hit.flow_id)).toEqual(['f505'])
  expect(search.back()).toMatchObject({ after: 'next503' })
})

test('automatic continuation aggregates coverage without double counting hits, then yields to the operator', () => {
  const search = useTrafficSearch()
  search.start({ q: 'sample' })
  for (let i=0; i<3; i++) expect(search.receive(page(i, true))?.after).toBe(`next${i}`)
  expect(search.receive(page(2, true))).toBeUndefined()
  expect(search.result.value?.coverage.scanned).toBe(80)
  expect(search.result.value?.items).toHaveLength(3)
  search.clear()
  search.receive(page(5))
  expect(search.result.value).toBeUndefined()
})
