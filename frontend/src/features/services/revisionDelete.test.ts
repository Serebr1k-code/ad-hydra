import { expect, test } from 'bun:test'
import { ApiError } from '@/shared/api/client'
import { deleteWithFreshRevision } from './revisionDelete'

test('deletes with the revision from a fresh list read', async () => {
  const calls: number[] = []
  await deleteWithFreshRevision({
    id: 'svc-1',
    list: async () => ({ revision: 5 }),
    remove: async (_id, revision) => { calls.push(revision) },
  })
  expect(calls).toEqual([5])
})

test('a revision_conflict retries once with the fresh revision instead of failing', async () => {
  const calls: number[] = []
  let listReads = 0
  await deleteWithFreshRevision({
    id: 'svc-1',
    list: async () => { listReads++; return { revision: listReads === 1 ? 5 : 7 } },
    remove: async (_id, revision) => {
      calls.push(revision)
      if (revision === 5) throw new ApiError('Request failed (409)', 409, 'revision_conflict')
    },
  })
  expect(calls).toEqual([5, 7])
  expect(listReads).toBe(2)
})

test('a stale 409 without a code (older Core) still retries once', async () => {
  const calls: number[] = []
  let attempts = 0
  await deleteWithFreshRevision({
    id: 'svc-1',
    list: async () => ({ revision: 3 }),
    remove: async (_id, revision) => {
      calls.push(revision)
      if (attempts++ === 0) throw new ApiError('Request failed (409)', 409)
    },
  })
  expect(calls).toEqual([3, 3])
})

test('other errors are rethrown without a retry', async () => {
  const remove = async () => { throw new ApiError('Request failed (500)', 500, 'request_failed') }
  let listReads = 0
  await expect(deleteWithFreshRevision({
    id: 'svc-1',
    list: async () => { listReads++; return { revision: 5 } },
    remove,
  })).rejects.toMatchObject({ code: 'request_failed' })
  expect(listReads).toBe(1)
})

test('a conflict that persists after the single retry surfaces as revision_conflict', async () => {
  const remove = async (_id: string, revision: number) => {
    throw new ApiError('Request failed (409)', 409, 'revision_conflict')
  }
  await expect(deleteWithFreshRevision({
    id: 'svc-1',
    list: async () => ({ revision: 5 }),
    remove,
  })).rejects.toMatchObject({ code: 'revision_conflict' })
})
